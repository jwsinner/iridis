//! Inline values at line ends (DBG-10; ADR 0554), as IntelliJ shows them while paused:
//! `conn: %Plug.Conn{…}   params: %{"id" => "7"}` after the lines of the stopped function
//! that use those names, up to the execution line.
//!
//! The values are the top frame's previews from the stop (no request to the VM). The lines
//! come from the editor's text: from the nearest `def`/`defp`/`defmacro`/`fn` head above the
//! execution line down to it, each variable shown on the last of those lines that names it
//! (outside strings and comments), at most [`PER_LINE`] per line and [`VALUE_CHARS`]
//! characters per value. A pipeline's stages (DBG-06; ADR 0880) show the value each
//! returned at the end of the stage's line, `→ [2, 4, 6]`, before the variables there (a line
//! with several stages shows the last one's). The editor draws them as inlay hints in the muted colour (gpui-kit's
//! `InlayHintProvider`); they are read-only, the caret steps over them, and they go when the
//! process resumes.

use std::cell::RefCell;
use std::ops::Range;

use gpui_kit::component::input::{InlayHintProvider, Rope};
use gpui_kit::{App, Task, Window};
use ide_lsp::lsp_types as lsp;

/// Most values on one line.
pub const PER_LINE: usize = 4;
/// Longest value text (characters) before it is cut with `…`.
pub const VALUE_CHARS: usize = 60;
/// How far up the function head is looked for.
const MAX_SCAN: usize = 400;

/// The hints of a stop: (0-based line, label), sorted by line. `stages`: the pipeline
/// stages' values, (1-based line, preview), in evaluation order.
pub fn hints(
    text: &str,
    exec_line: u32,
    vars: &[(String, String)],
    stages: &[(u32, String)],
) -> Vec<(u32, String)> {
    if (vars.is_empty() && stages.is_empty()) || exec_line == 0 {
        return Vec::new();
    }
    let lines: Vec<&str> = text.split('\n').collect();
    let exec = (exec_line - 1) as usize;
    if exec >= lines.len() {
        return Vec::new();
    }
    let mut start = exec;
    for i in (exec.saturating_sub(MAX_SCAN)..=exec).rev() {
        start = i;
        if is_head(lines[i]) {
            break;
        }
    }
    // (line, 0 = stage | 1 = variable, index): a stage's value first on its line.
    let mut at: Vec<(usize, u8, usize)> = Vec::new();
    for (si, (line, _)) in stages.iter().enumerate() {
        let Some(l) = (*line as usize).checked_sub(1) else {
            continue;
        };
        if !(start..=exec).contains(&l) {
            continue;
        }
        // The last stage of a line is the line's value.
        at.retain(|&(l2, k, _)| !(l2 == l && k == 0));
        at.push((l, 0, si));
    }
    // The last line in start..=exec that names each variable.
    for (vi, (name, _)) in vars.iter().enumerate() {
        if name.starts_with('&') || name.starts_with('|') {
            continue;
        }
        if let Some(l) = (start..=exec).rev().find(|&l| names(lines[l], name)) {
            at.push((l, 1, vi));
        }
    }
    at.sort();
    let mut out: Vec<(u32, String)> = Vec::new();
    let mut i = 0;
    while i < at.len() {
        let line = at[i].0;
        let mut label = String::new();
        let mut n = 0;
        while i < at.len() && at[i].0 == line {
            if n < PER_LINE {
                if !label.is_empty() {
                    label.push_str("   ");
                }
                if at[i].1 == 0 {
                    label.push_str("→ ");
                    label.push_str(&cut(&stages[at[i].2].1));
                } else {
                    let (name, value) = &vars[at[i].2];
                    label.push_str(name);
                    label.push_str(": ");
                    label.push_str(&cut(value));
                }
                n += 1;
            }
            i += 1;
        }
        out.push((line as u32, label));
    }
    out
}

fn cut(v: &str) -> String {
    let one: String = v.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() <= VALUE_CHARS {
        return one;
    }
    let mut s: String = one.chars().take(VALUE_CHARS - 1).collect();
    s.push('…');
    s
}

/// A function head: `def x(…)`, `defp`, `defmacro(p)`, or an `fn … ->` on its own.
fn is_head(line: &str) -> bool {
    let t = line.trim_start();
    ["def ", "defp ", "defmacro ", "defmacrop ", "defn "]
        .iter()
        .any(|k| t.starts_with(k))
}

/// Whether `line` names the variable `name` as a whole word, outside strings and comments.
fn names(line: &str, name: &str) -> bool {
    let b = line.as_bytes();
    let n = name.as_bytes();
    let mut i = 0;
    let mut in_str = false;
    while i < b.len() {
        let c = b[i];
        if in_str {
            if c == b'\\' {
                i += 2;
                continue;
            }
            if c == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        match c {
            b'"' => in_str = true,
            b'#' => return false,
            _ if b[i..].starts_with(n) => {
                let before = i.checked_sub(1).map(|j| b[j]);
                let after = b.get(i + n.len()).copied();
                let word = |x: Option<u8>| {
                    x.is_some_and(|x| x.is_ascii_alphanumeric() || matches!(x, b'_' | b'?' | b'!'))
                };
                // `:conn` is an atom, `.conn` a field, `conn:` a keyword key.
                let atomish = matches!(before, Some(b':') | Some(b'.') | Some(b'@'))
                    || (after == Some(b':') && b.get(i + n.len() + 1) == Some(&b' '));
                if !word(before) && !word(after) && !atomish {
                    return true;
                }
            }
            _ => {}
        }
        i += 1;
    }
    false
}

/// The inlay provider of one tab: the hints of the current stop, as LSP inlay hints at the
/// ends of their lines.
#[derive(Default)]
pub struct InlineValues {
    /// (0-based line, label), sorted.
    pub hints: RefCell<Vec<(u32, String)>>,
}

impl InlayHintProvider for InlineValues {
    fn inlay_hints(
        &self,
        text: &Rope,
        range: Range<usize>,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Task<anyhow::Result<Vec<lsp::InlayHint>>> {
        let hints = self.hints.borrow();
        let mut out = Vec::with_capacity(hints.len());
        let lt = ide_doc::ropey::LineType::LF;
        let first = text.byte_to_line_idx(range.start.min(text.len()), lt) as u32;
        let last = text.byte_to_line_idx(range.end.min(text.len()), lt) as u32;
        for (line, label) in hints.iter() {
            if *line < first || *line > last || (*line as usize) >= text.len_lines(lt) {
                continue;
            }
            let l = text.line(*line as usize, lt);
            let s = l.to_string();
            let content = s.trim_end_matches(['\n', '\r']);
            let character: u32 = content.encode_utf16().count() as u32;
            out.push(lsp::InlayHint {
                position: lsp::Position {
                    line: *line,
                    character,
                },
                label: lsp::InlayHintLabel::String(label.clone()),
                kind: None,
                text_edits: None,
                tooltip: None,
                padding_left: Some(true),
                padding_right: None,
                data: None,
            });
        }
        Task::ready(Ok(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: &str = "\
defmodule ShopWeb.ProductController do
  use ShopWeb, :controller

  def index(conn, _params) do
    products = Catalog.list_products()
    render(conn, :index, products: products)
  end

  def show(conn, %{\"id\" => id}) do
    product = Catalog.get_product!(id) # conn is not here
    render(conn, :show, product: product)
  end
end
";

    fn vars(v: &[(&str, &str)]) -> Vec<(String, String)> {
        v.iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    #[test]
    fn values_go_on_the_last_line_that_names_them() {
        let v = vars(&[
            (
                "conn",
                "%Plug.Conn{adapter: {Plug.Cowboy.Conn, :...}, assigns: %{}, halted: false, host: \"localhost\"}",
            ),
            ("_params", "%{}"),
            ("products", "[%Shop.Product{id: 1}]"),
        ]);
        let h = hints(SRC, 6, &v, &[]);
        assert_eq!(
            h,
            [
                (3, "_params: %{}".to_owned()),
                // `products:` the keyword key does not count, `products` the value does.
                (
                    5,
                    "conn: %Plug.Conn{adapter: {Plug.Cowboy.Conn, :...}, assigns: %{},…   \
                     products: [%Shop.Product{id: 1}]"
                        .to_owned()
                ),
            ]
        );
        // Only lines up to the execution line count.
        let h = hints(SRC, 5, &v, &[]);
        assert_eq!(h.iter().map(|x| x.0).collect::<Vec<_>>(), [3, 4]);
    }

    /// DBG-13 item 3: stop at line 9 of the phoenix fixture's controller, click line 11,
    /// Ctrl+F10. Line 6's `_params` must keep its value at both stops, and its hint must
    /// be the same, so the editor's inlay for it does not change between them (variables as
    /// the engine reports them at both stops; ADR 0654).
    #[test]
    fn run_to_cursor_from_line_9_to_11_keeps_line_6s_value() {
        let src = include_str!(
            "../../../../fixtures/phoenix/lib/shop_web/controllers/product_controller.ex"
        );
        let v = vars(&[
            ("_params", "%{}"),
            (
                "conn",
                "%Plug.Conn{adapter: {Bandit.Adapter, :...}, assigns: %{flash: %{}}}",
            ),
            (
                "products",
                "[%Shop.Catalog.Product{id: 1, name: \"Keyboard\"}]",
            ),
        ]);
        let at9 = hints(src, 9, &v, &[]);
        let at11 = hints(src, 11, &v, &[]);
        assert_eq!(at9.iter().map(|h| h.0).collect::<Vec<_>>(), [5, 6, 8]);
        assert_eq!(at11.iter().map(|h| h.0).collect::<Vec<_>>(), [5, 10]);
        assert_eq!(at9[0], (5, "_params: %{}".to_owned()));
        assert_eq!(at9[0], at11[0]);
        // The resume between the stops clears them (no variables), and the stop at 11
        // brings line 6's back.
        assert!(hints(src, 11, &[], &[]).is_empty());
    }

    #[test]
    fn strings_comments_atoms_and_other_functions_are_skipped() {
        let v = vars(&[
            ("conn", "%Plug.Conn{}"),
            ("id", "\"7\""),
            ("product", "nil"),
        ]);
        let h = hints(SRC, 10, &v, &[]);
        // Line 9 (0-based) mentions `conn` only in a comment; the head is line 8.
        assert_eq!(
            h,
            [
                (8, "conn: %Plug.Conn{}".to_owned()),
                (9, "id: \"7\"   product: nil".to_owned()),
            ]
        );
        assert!(!names("x = :conn", "conn"));
        assert!(!names("a.conn", "conn"));
        assert!(!names("\"conn\"", "conn"));
        assert!(names("conn |> put(:a)", "conn"));
        assert!(!names("connection", "conn"));
    }

    /// DBG-06: each stage's value at the end of its line, up to the execution line; the
    /// last stage of a line that has several; the engine's `|>N` names never as variables.
    #[test]
    fn pipeline_stages_show_their_values_on_their_lines() {
        let src = "\
defmodule Shop.Stepping.Vars do
  def stages(list) do
    list
    |> Enum.map(&(&1 * 3))
    |> Enum.filter(&(rem(&1, 2) == 1))
    |> Enum.map(&Integer.to_string/1) |> Enum.join(\",\")
  end
end
";
        let v = vars(&[("list", "[1, 2, 3]"), ("|>1", "[3, 6, 9]")]);
        let stages = vec![
            (4, "[3, 6, 9]".to_owned()),
            (5, "[3, 9]".to_owned()),
            (6, "[\"3\", \"9\"]".to_owned()),
            (6, "\"3,9\"".to_owned()),
        ];
        // Stopped on line 5 (before `Enum.filter` ran): stages up to line 5.
        let h = hints(src, 5, &v, &stages[..1]);
        assert_eq!(
            h,
            [
                (2, "list: [1, 2, 3]".to_owned()),
                (3, "→ [3, 6, 9]".to_owned()),
            ]
        );
        // Past the pipeline's end: line 6 shows its last stage's value.
        let h = hints(src, 7, &v, &stages);
        assert_eq!(
            h.iter().map(|x| x.1.as_str()).collect::<Vec<_>>(),
            ["list: [1, 2, 3]", "→ [3, 6, 9]", "→ [3, 9]", "→ \"3,9\""]
        );
        // Stages alone (no variables) still show.
        assert_eq!(hints(src, 7, &[], &stages).len(), 3);
    }
}
