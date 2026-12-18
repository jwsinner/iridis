//! Hover and completion documentation from Expert, made safe to render as native text (no
//! webview; ADR 0243).
//!
//! The editor's hover popover renders Markdown with gpui-component's text view (which also
//! renders HTML through html5ever) and opens a clicked link with the OS. Expert's hovers
//! come from `@doc`/`@moduledoc` of the project and its dependencies, which anyone can
//! write. So they go through the same sanitizer as installed-dependency docs (ide-hex,
//! ADR 0234): GFM is parsed into blocks and inlines, raw HTML is dropped, images become
//! labelled links that are never fetched, links stay links only for `http(s)` targets, and
//! the result is re-serialized with every Markdown/HTML-significant character escaped. Code
//! (fenced blocks and inline spans) keeps its text.
//!
//! Text longer than [`MAX_BYTES`] is cut at a line break first (with a note), which also
//! bounds the parse.

/// Longest documentation kept (bytes).
pub const MAX_BYTES: usize = 24 * 1024;

/// See the module docs.
pub fn sanitize(md: &str) -> String {
    let (md, cut) = if md.len() > MAX_BYTES {
        let mut end = MAX_BYTES;
        while !md.is_char_boundary(end) {
            end -= 1;
        }
        let end = md[..end].rfind('\n').unwrap_or(end);
        (&md[..end], true)
    } else {
        (md, false)
    };
    let mut out = ide_hex::docs::sanitize(md, None).to_markdown();
    if cut {
        out.push_str("\n*(documentation truncated)*\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::sanitize;

    #[test]
    fn html_is_dropped_but_code_is_kept() {
        let md = "Hello <b>bold</b> <script>alert(1)</script>\n\n\
                  `<b>kept</b>` and a <- b\n\n\
                  ```elixir\nEnum.map(list, & &1)\n```\n";
        let s = sanitize(md);
        assert!(!s.contains("<b>bold"), "{s}");
        assert!(!s.contains("<script"), "{s}");
        assert!(s.contains("`<b>kept</b>`"), "{s}");
        assert!(s.contains("Enum.map(list, & &1)"), "{s}");
        assert!(s.contains("\\<\\- b"), "{s}");
    }

    #[test]
    fn links_stay_links_only_for_the_web() {
        let s = sanitize(
            "See [docs](https://hexdocs.pm/elixir/Enum.html), [x](file:///etc/passwd), \
             [y](javascript:alert(1)) and ![img](https://e.com/a.png)\n",
        );
        assert!(s.contains("(<https://hexdocs.pm/elixir/Enum.html>)"), "{s}");
        assert!(!s.contains("(<file:"), "{s}");
        assert!(!s.contains("(<javascript:"), "{s}");
        assert!(!s.contains("![img]"), "{s}");
    }

    #[test]
    fn long_docs_are_cut() {
        let md = "line of documentation\n\n".repeat(5000);
        let s = sanitize(&md);
        assert!(s.len() < super::MAX_BYTES + 200);
        assert!(s.ends_with("*(documentation truncated)*\n"));
    }
}
