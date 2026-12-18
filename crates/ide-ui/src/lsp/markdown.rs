//! Hover Markdown from Expert, made safe to render as native text (no webview; ADR 0243).
//!
//! The editor's hover popover renders Markdown with gpui-component's text view and opens a
//! clicked link with the OS. Expert's hovers come from `@doc`/`@moduledoc` of the project
//! and its dependencies, which anyone can write, so before rendering:
//!
//! - raw HTML tags and comments outside code are dropped (their text stays);
//! - images become their alt text (no fetching);
//! - links keep their text, and stay links only for `http(s)` targets (no `file:`,
//!   `javascript:` or custom schemes handed to the OS);
//! - the text is capped at [`MAX_BYTES`].
//!
//! Code (fenced blocks and inline spans) passes through unchanged.

use std::sync::OnceLock;

use regex::Regex;

/// Longest hover kept (bytes); longer docs are cut at a line break with a note.
pub const MAX_BYTES: usize = 24 * 1024;

fn html_tag() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"<!--.*?-->|</?[A-Za-z][A-Za-z0-9-]*(\s[^<>]*)?/?>").unwrap())
}

fn autolink() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"<([a-zA-Z][a-zA-Z0-9+.-]*:[^<>\s]*)>").unwrap())
}

fn link() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    // ![alt](url) or [text](url "title")
    R.get_or_init(|| Regex::new(r"(!?)\[([^\]]*)\]\(([^)\s]*)(\s+[^)]*)?\)").unwrap())
}

fn is_web(url: &str) -> bool {
    let u = url.trim().to_ascii_lowercase();
    u.starts_with("https://") || u.starts_with("http://")
}

/// One run of prose (no code).
fn prose(s: &str, out: &mut String) {
    let s = autolink().replace_all(s, |c: &regex::Captures<'_>| {
        if is_web(&c[1]) {
            format!("[{0}]({0})", &c[1])
        } else {
            c[1].to_owned()
        }
    });
    let s = html_tag().replace_all(&s, "");
    let s = link().replace_all(&s, |c: &regex::Captures<'_>| {
        let text = &c[2];
        if &c[1] == "!" {
            text.to_owned()
        } else if is_web(&c[3]) {
            format!("[{text}]({})", c[3].trim())
        } else {
            text.to_owned()
        }
    });
    out.push_str(&s);
}

/// The sanitized Markdown (see the module docs).
pub fn sanitize(md: &str) -> String {
    let mut out = String::with_capacity(md.len().min(MAX_BYTES) + 32);
    let mut fence: Option<&str> = None;
    for line in md.split_inclusive('\n') {
        if out.len() > MAX_BYTES {
            out.push_str("\n\n*(documentation truncated)*\n");
            break;
        }
        let trimmed = line.trim_start();
        match fence {
            Some(f) => {
                out.push_str(line);
                if trimmed.starts_with(f) {
                    fence = None;
                }
                continue;
            }
            None => {
                if trimmed.starts_with("```") {
                    fence = Some("```");
                    out.push_str(line);
                    continue;
                }
                if trimmed.starts_with("~~~") {
                    fence = Some("~~~");
                    out.push_str(line);
                    continue;
                }
            }
        }
        // Inline code spans pass through: split on backticks (odd segments are code).
        for (i, seg) in line.split('`').enumerate() {
            if i > 0 {
                out.push('`');
            }
            if i % 2 == 1 {
                out.push_str(seg);
            } else {
                prose(seg, &mut out);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::sanitize;

    #[test]
    fn html_is_dropped_but_code_is_kept() {
        let md = "Hello <b>bold</b> <!-- c --> <script>alert(1)</script>\n\
                  `<b>kept</b>` and a <- b and <<1, 2>>\n\
                  ```html\n<div>also kept</div>\n```\nafter <br/>\n";
        let s = sanitize(md);
        assert!(s.contains("Hello bold  alert(1)\n"), "{s}");
        assert!(s.contains("`<b>kept</b>`"), "{s}");
        assert!(s.contains("a <- b and <<1, 2>>"), "{s}");
        assert!(s.contains("<div>also kept</div>"), "{s}");
        assert!(s.contains("after \n"), "{s}");
    }

    #[test]
    fn links_stay_links_only_for_the_web() {
        let s = sanitize(
            "See [docs](https://hexdocs.pm/elixir/Enum.html), [x](file:///etc/passwd), \
             [y](javascript:alert(1)), ![img](https://e.com/a.png) <https://elixir-lang.org> \
             <file:///tmp/a>\n",
        );
        assert!(
            s.contains("[docs](https://hexdocs.pm/elixir/Enum.html)"),
            "{s}"
        );
        assert!(!s.contains("file:///etc"), "{s}");
        assert!(!s.contains("javascript:"), "{s}");
        assert!(s.contains(" x, "), "{s}");
        assert!(!s.contains("a.png"), "{s}");
        assert!(
            s.contains("[https://elixir-lang.org](https://elixir-lang.org)"),
            "{s}"
        );
        assert!(s.contains("file:///tmp/a"), "{s}");
        assert!(!s.contains("<file:"), "{s}");
    }

    #[test]
    fn long_docs_are_cut() {
        let md = "line of documentation\n".repeat(5000);
        let s = sanitize(&md);
        assert!(s.len() < super::MAX_BYTES + 200);
        assert!(s.ends_with("*(documentation truncated)*\n"));
    }
}
