//! The macro viewer's side of the editor (C-18; ADRs 0503, 0504): what the viewer reads when
//! typing pauses ([`MacroCursor`]), the `unquote` marks it draws in the macro's source, and
//! the hover that links a source `unquote` to its output.
//!
//! Nothing here runs per keystroke: [`Editors::macro_cursor`] is called by the viewer's own
//! debounce timer, the marks are range decorations the editor moves with edits by itself,
//! and the mouse handler is attached only while the viewer watches a file.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::component::input::{
    InputHit, InputHitArea, RangeDecoration, RangeDecorationStyle, TextDecoration,
};
use gpui_kit::*;
use ide_index::DefKind;

use super::{Editors, EditorsEvent};

/// The wavy underline under an expansion error's location.
const SQUIGGLE: Pixels = px(1.);

/// The cursor as the macro viewer needs it: the active Elixir file, its text and where the
/// cursor is, and whether it is inside a macro definition.
pub struct MacroCursor {
    /// The file.
    pub path: PathBuf,
    /// Its current text (unsaved edits included).
    pub text: Arc<str>,
    /// The document's version (an unchanged file and cursor need no new expansion).
    pub version: ide_doc::Version,
    /// The cursor's byte offset.
    pub offset: usize,
    /// One-based line.
    pub line: u32,
    /// One-based column in characters (Elixir's columns).
    pub column: u32,
    /// The cursor is inside a macro (or a function returning a `quote`, such as
    /// `ShopWeb.controller/0`): authoring mode.
    pub authoring: Option<Authoring>,
}

/// The macro definition around the cursor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Authoring {
    /// The module, fully nested (`SampleBank.Macros`).
    pub module: String,
    /// The macro's (or function's) name.
    pub function: String,
    /// `defmacro`, `def`…
    pub kind: DefKind,
    /// The module defines `__using__`: its quote-returning functions are reached through
    /// `use Module, :function`.
    pub using: bool,
}

/// The viewer's marks in one file: the `unquote` sites (byte ranges of the text the request
/// was made for), the hovered one, and an error location.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MacroMarks {
    /// The file.
    pub path: PathBuf,
    /// `(unquote ID, byte range)`, in source order.
    pub sites: Vec<(u32, Range<usize>)>,
    /// The `unquote` highlighted on both sides.
    pub hovered: Option<u32>,
    /// An error's location (underlined).
    pub error: Option<Range<usize>>,
}

/// What the viewer watches (set while it is open).
pub(super) struct MacroWatch {
    pub marks: MacroMarks,
    /// The site under the mouse, as last reported.
    pub under_mouse: Option<u32>,
}

impl Editors {
    /// The active Elixir tab's [`MacroCursor`], or `None` (no tab, another language).
    pub fn macro_cursor(&self, cx: &App) -> Option<MacroCursor> {
        let tab = self.active()?;
        if !tab.lang.is_elixir() {
            return None;
        }
        let doc = self.store.get(tab.doc)?;
        let text: Arc<str> = Arc::from(doc.text_string());
        let offset = tab.state.read(cx).cursor().min(text.len());
        let (line, column) = line_column(&text, offset);
        let authoring = tab
            .parse
            .as_ref()
            .and_then(|p| authoring_at(p.borrow().file.symbols(), &text, offset));
        Some(MacroCursor {
            path: tab.path.clone(),
            text,
            version: doc.version(),
            offset,
            line,
            column,
            authoring,
        })
    }

    /// The macro driver: the cursor at a one-based line and character column.
    pub fn perf_set_cursor(
        &mut self,
        line: u32,
        column: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab) = self.active() {
            let position = gpui_kit::component::input::Position {
                line: line.saturating_sub(1),
                character: column.saturating_sub(1),
            };
            tab.state
                .update(cx, |s, cx| s.set_cursor_position(position, window, cx));
        }
    }

    /// The version of the open document at `path`.
    pub fn doc_version(&self, path: &Path) -> Option<ide_doc::Version> {
        let tab = self.tabs.iter().find(|t| t.path == path)?;
        Some(self.store.get(tab.doc)?.version())
    }

    /// Starts (`Some`) or stops (`None`) the viewer's marks and hover. Repaints only the tabs
    /// whose marks changed.
    pub fn set_macro_marks(&mut self, marks: Option<MacroMarks>, cx: &mut Context<Self>) {
        let same = match (&self.macro_watch, &marks) {
            (Some(w), Some(m)) => &w.marks == m,
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        let p = crate::design::colors(cx);
        let (frame, fill, edge, danger) = (p.border_strong, p.info_tint, p.info, p.danger);
        for tab in &mut self.tabs {
            let mine = marks.as_ref().filter(|m| m.path == tab.path);
            let decos: Vec<RangeDecoration> = mine
                .map(|m| {
                    let mut v = Vec::with_capacity(m.sites.len() + 1);
                    for (id, r) in &m.sites {
                        if m.hovered == Some(*id) {
                            v.push(
                                RangeDecoration::new(r.clone())
                                    .with_style(RangeDecorationStyle::Fill)
                                    .with_color(fill),
                            );
                            v.push(RangeDecoration::new(r.clone()).with_color(edge));
                        } else {
                            v.push(RangeDecoration::new(r.clone()).with_color(frame));
                        }
                    }
                    v
                })
                .unwrap_or_default();
            match &tab.macro_marks {
                Some(c) => c.set(decos, cx),
                None if !decos.is_empty() => {
                    let c = tab
                        .state
                        .update(cx, |s, cx| s.create_range_decorations_collection(decos, cx));
                    tab.macro_marks = Some(c);
                }
                None => {}
            }
            let squiggle: Vec<TextDecoration> = mine
                .and_then(|m| m.error.clone())
                .map(|r| {
                    let style = HighlightStyle {
                        underline: Some(UnderlineStyle {
                            thickness: SQUIGGLE,
                            color: Some(danger),
                            wavy: true,
                        }),
                        ..Default::default()
                    };
                    vec![TextDecoration::new(r, style)]
                })
                .unwrap_or_default();
            match &tab.macro_error {
                Some(c) => c.set(squiggle, cx),
                None if !squiggle.is_empty() => {
                    let c = tab
                        .state
                        .update(cx, |s, cx| s.create_decorations_collection(squiggle, cx));
                    tab.macro_error = Some(c);
                }
                None => {}
            }
        }
        self.macro_watch = marks.map(|marks| MacroWatch {
            marks,
            under_mouse: None,
        });
    }

    /// The viewer watches a file: is it the active one?
    pub(super) fn macro_watching_active(&self) -> bool {
        match (&self.macro_watch, self.active()) {
            (Some(w), Some(t)) => w.marks.path == t.path && !w.marks.sites.is_empty(),
            _ => false,
        }
    }

    /// The mouse moved over the active editor while the viewer watches it: report the
    /// `unquote` under it when that changes.
    pub(super) fn macro_mouse_move(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(tab) = self.active() else {
            return;
        };
        let hit = tab.state.read(cx).hit_test(position);
        let Some(w) = &mut self.macro_watch else {
            return;
        };
        let id = match hit {
            Some(InputHit {
                area: InputHitArea::Text { offset, .. },
                ..
            }) => innermost(&w.marks.sites, offset),
            _ => None,
        };
        if id != w.under_mouse {
            w.under_mouse = id;
            cx.emit(EditorsEvent::MacroHover(id));
        }
    }
}

/// The innermost site containing `offset` (sites nest: `unquote(a(unquote(b)))` at depth 2
/// is not tracked, but sibling ranges may touch).
fn innermost(sites: &[(u32, Range<usize>)], offset: usize) -> Option<u32> {
    sites
        .iter()
        .filter(|(_, r)| r.start <= offset && offset < r.end)
        .min_by_key(|(_, r)| r.end - r.start)
        .map(|(id, _)| *id)
}

/// One-based line and character column of a byte offset.
pub fn line_column(text: &str, offset: usize) -> (u32, u32) {
    let offset = floor_char_boundary(text, offset);
    let before = &text[..offset];
    let line = before.bytes().filter(|&b| b == b'\n').count() as u32 + 1;
    let start = before.rfind('\n').map_or(0, |i| i + 1);
    let column = text[start..offset].chars().count() as u32 + 1;
    (line, column)
}

/// The byte range of a one-based line (without its newline), clamped to the text.
pub fn line_range(text: &str, line: u32) -> Option<Range<usize>> {
    if line == 0 {
        return None;
    }
    let mut start = 0usize;
    for _ in 1..line {
        start += text[start..].find('\n')? + 1;
    }
    let end = text[start..].find('\n').map_or(text.len(), |i| start + i);
    // Underline the code, not the indentation.
    let lead = text[start..end].len() - text[start..end].trim_start().len();
    (start + lead < end).then_some(start + lead..end)
}

fn floor_char_boundary(text: &str, mut i: usize) -> usize {
    i = i.min(text.len());
    while !text.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// The macro definition around `offset`: a `defmacro`/`defmacrop`, or a `def`/`defp` whose
/// body has a `quote` in a module that defines macros.
fn authoring_at(syms: &ide_index::FileSymbols, text: &str, offset: usize) -> Option<Authoring> {
    let at = offset as u32;
    let f = syms
        .functions
        .iter()
        .filter(|f| f.span.start_byte <= at && at <= f.span.end_byte)
        .min_by_key(|f| f.span.end_byte - f.span.start_byte)?;
    let slice = |s: &ide_index::Span| text.get(s.start_byte as usize..s.end_byte as usize);
    let defines_macros = |module: u32| {
        syms.functions
            .iter()
            .any(|g| g.module == module && matches!(g.kind, DefKind::Defmacro | DefKind::Defmacrop))
    };
    let using = syms.functions.iter().any(|g| {
        g.module == f.module && g.kind == DefKind::Defmacro && slice(&g.name) == Some("__using__")
    });
    match f.kind {
        DefKind::Defmacro | DefKind::Defmacrop => {}
        DefKind::Def | DefKind::Defp => {
            let body = slice(&f.span)?;
            if !defines_macros(f.module) || !body.contains("quote") {
                return None;
            }
        }
        _ => return None,
    }
    Some(Authoring {
        module: module_name(syms, text, f.module)?,
        function: slice(&f.name)?.to_owned(),
        kind: f.kind,
        using,
    })
}

/// A module's full name: its own name after its parents' (`defmodule Outer do defmodule
/// Inner` is `Outer.Inner`).
fn module_name(syms: &ide_index::FileSymbols, text: &str, ix: u32) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    let mut i = ix;
    for _ in 0..32 {
        let m = syms.modules.get(i as usize)?;
        parts.push(text.get(m.name.start_byte as usize..m.name.end_byte as usize)?);
        if m.parent == ide_index::NONE {
            break;
        }
        i = m.parent;
    }
    parts.reverse();
    Some(parts.join("."))
}

#[cfg(test)]
mod tests {
    use super::{DefKind, authoring_at, innermost, line_column, line_range};

    #[test]
    fn line_and_character_columns() {
        let t = "défmodule A do\n  x\nend";
        assert_eq!(line_column(t, 0), (1, 1));
        assert_eq!(line_column(t, 3), (1, 3)); // after "dé" (é is two bytes)
        assert_eq!(line_column(t, 18), (2, 3));
        assert_eq!(line_range(t, 2), Some(18..19));
        assert_eq!(line_range(t, 9), None);
    }

    #[test]
    fn authoring_inside_macros_and_quote_functions() {
        let src = "defmodule Web do\n  def controller do\n    quote do\n      import Plug.Conn\n    end\n  end\n\n  def plain, do: 1\n\n  defmacro __using__(which), do: apply(__MODULE__, which, [])\nend\n";
        let parsed = ide_index::ParsedFile::new(src);
        let syms = parsed.symbols();
        let at = |needle: &str| src.find(needle).unwrap();
        let a = authoring_at(syms, src, at("import Plug")).expect("in controller");
        assert_eq!(a.module, "Web");
        assert_eq!(a.function, "controller");
        assert!(a.using);
        assert_eq!(authoring_at(syms, src, at("do: 1")), None);
        let u = authoring_at(syms, src, at("apply(")).expect("in __using__");
        assert_eq!(u.function, "__using__");
        assert_eq!(u.kind, DefKind::Defmacro);
    }

    #[test]
    fn nested_module_names() {
        let src =
            "defmodule Outer do\n  defmodule Inner do\n    defmacro m(x), do: x\n  end\nend\n";
        let parsed = ide_index::ParsedFile::new(src);
        let a = authoring_at(parsed.symbols(), src, src.find("do: x").unwrap()).unwrap();
        assert_eq!(a.module, "Outer.Inner");
        assert!(!a.using);
    }

    #[test]
    fn innermost_site() {
        let sites = vec![(0, 0..20), (1, 5..10)];
        assert_eq!(innermost(&sites, 6), Some(1));
        assert_eq!(innermost(&sites, 2), Some(0));
        assert_eq!(innermost(&sites, 20), None);
    }
}
