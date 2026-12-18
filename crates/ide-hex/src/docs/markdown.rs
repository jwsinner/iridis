//! Documentation Markdown as sanitized data (ADR 0234).
//!
//! Parsed with `markdown` (CommonMark and GFM), then reduced to blocks and inlines the GUI
//! renders natively. Raw HTML is dropped, images become links (nothing is loaded
//! automatically), and links keep only `http`/`https` targets or relative HexDocs targets
//! resolved against the version's docs URL; everything else stays as plain text.
//! [`SanitizedDoc::to_markdown`] re-serializes the result with every HTML-significant
//! character escaped, for a Markdown view that would otherwise interpret HTML.

use std::collections::HashMap;
use std::fmt::Write as _;

use markdown::mdast::Node;

/// Inline content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Inline {
    /// Plain text.
    Text(String),
    /// `code`.
    Code(String),
    /// *emphasis*.
    Emphasis(Vec<Inline>),
    /// **strong**.
    Strong(Vec<Inline>),
    /// ~~deleted~~.
    Strike(Vec<Inline>),
    /// A link with a safe absolute URL.
    Link {
        /// `http://` or `https://` URL.
        url: String,
        /// Link text.
        children: Vec<Inline>,
    },
    /// Hard line break.
    Break,
}

/// Block content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    /// `#`–`######`.
    Heading {
        /// 1–6.
        level: u8,
        /// Text.
        inlines: Vec<Inline>,
    },
    /// A paragraph.
    Paragraph(Vec<Inline>),
    /// Fenced or indented code.
    Code {
        /// Info string's language (`elixir`, `iex`).
        lang: Option<String>,
        /// The code.
        text: String,
    },
    /// A list.
    List {
        /// Numbered.
        ordered: bool,
        /// First number for ordered lists.
        start: u32,
        /// Items, each a sequence of blocks.
        items: Vec<Vec<Block>>,
    },
    /// > quote.
    Quote(Vec<Block>),
    /// `---`.
    Rule,
    /// A GFM table.
    Table {
        /// Rows, the first is the header; each row is cells of inlines.
        rows: Vec<Vec<Vec<Inline>>>,
    },
}

/// A sanitized document.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SanitizedDoc {
    /// Blocks in order.
    pub blocks: Vec<Block>,
    /// Raw HTML fragments removed.
    pub dropped_html: u32,
    /// Images turned into links (or text when their URL was unsafe).
    pub images: u32,
    /// Links whose target was not allowed (kept as text).
    pub unsafe_links: u32,
}

/// Sanitizes Markdown. `base` is the HexDocs URL of the version the doc belongs to
/// (`https://jason.hexdocs.pm/1.4.5/`); relative links resolve against it, or become
/// text without it.
pub fn sanitize(md: &str, base: Option<&str>) -> SanitizedDoc {
    let mut s = Sanitizer {
        doc: SanitizedDoc::default(),
        defs: HashMap::new(),
        base,
    };
    let Ok(root) = markdown::to_mdast(md, &markdown::ParseOptions::gfm()) else {
        // GFM without MDX cannot fail; keep the text anyway.
        s.doc
            .blocks
            .push(Block::Paragraph(vec![Inline::Text(md.to_owned())]));
        return s.doc;
    };
    collect_defs(&root, &mut s.defs);
    if let Some(children) = root.children() {
        s.doc.blocks = s.blocks(children);
    }
    s.doc
}

fn collect_defs(n: &Node, out: &mut HashMap<String, String>) {
    if let Node::Definition(d) = n {
        out.entry(d.identifier.to_lowercase())
            .or_insert_with(|| d.url.clone());
    }
    if let Some(c) = n.children() {
        for x in c {
            collect_defs(x, out);
        }
    }
}

struct Sanitizer<'a> {
    doc: SanitizedDoc,
    defs: HashMap<String, String>,
    base: Option<&'a str>,
}

impl Sanitizer<'_> {
    fn blocks(&mut self, nodes: &[Node]) -> Vec<Block> {
        let mut out = Vec::new();
        for n in nodes {
            match n {
                Node::Heading(h) => out.push(Block::Heading {
                    level: h.depth.clamp(1, 6),
                    inlines: self.inlines(&h.children),
                }),
                Node::Paragraph(p) => {
                    let inl = self.inlines(&p.children);
                    if !inl.is_empty() {
                        out.push(Block::Paragraph(inl));
                    }
                }
                Node::Code(c) => out.push(Block::Code {
                    lang: c.lang.clone(),
                    text: c.value.clone(),
                }),
                Node::Math(m) => out.push(Block::Code {
                    lang: Some("math".to_owned()),
                    text: m.value.clone(),
                }),
                Node::List(l) => {
                    let items = l
                        .children
                        .iter()
                        .map(|i| self.blocks(i.children().map_or(&[][..], |v| v)))
                        .collect();
                    out.push(Block::List {
                        ordered: l.ordered,
                        start: l.start.unwrap_or(1),
                        items,
                    });
                }
                Node::Blockquote(q) => out.push(Block::Quote(self.blocks(&q.children))),
                Node::ThematicBreak(_) => out.push(Block::Rule),
                Node::Table(t) => {
                    let rows = t
                        .children
                        .iter()
                        .map(|r| {
                            r.children()
                                .map_or(&[][..], |v| v)
                                .iter()
                                .map(|c| self.inlines(c.children().map_or(&[][..], |v| v)))
                                .collect()
                        })
                        .collect();
                    out.push(Block::Table { rows });
                }
                Node::Html(_) => self.doc.dropped_html += 1,
                Node::Definition(_) => {}
                Node::FootnoteDefinition(f) => out.extend(self.blocks(&f.children)),
                other => {
                    // Anything else block-level: keep its text.
                    let inl = self.inlines(std::slice::from_ref(other));
                    if !inl.is_empty() {
                        out.push(Block::Paragraph(inl));
                    }
                }
            }
        }
        out
    }

    fn inlines(&mut self, nodes: &[Node]) -> Vec<Inline> {
        let mut out: Vec<Inline> = Vec::new();
        for n in nodes {
            match n {
                Node::Text(t) => push_text(&mut out, &t.value),
                Node::InlineCode(c) => out.push(Inline::Code(c.value.clone())),
                Node::InlineMath(m) => out.push(Inline::Code(m.value.clone())),
                Node::Emphasis(e) => out.push(Inline::Emphasis(self.inlines(&e.children))),
                Node::Strong(e) => out.push(Inline::Strong(self.inlines(&e.children))),
                Node::Delete(e) => out.push(Inline::Strike(self.inlines(&e.children))),
                Node::Break(_) => out.push(Inline::Break),
                Node::Html(_) => self.doc.dropped_html += 1,
                Node::Link(l) => {
                    let children = self.inlines(&l.children);
                    self.link(&mut out, &l.url, children);
                }
                Node::LinkReference(l) => {
                    let children = self.inlines(&l.children);
                    match self.defs.get(&l.identifier.to_lowercase()).cloned() {
                        Some(url) => self.link(&mut out, &url, children),
                        None => out.extend(children),
                    }
                }
                Node::Image(i) => {
                    self.doc.images += 1;
                    let alt = if i.alt.is_empty() { "image" } else { &i.alt };
                    let children = vec![Inline::Text(format!("[image: {alt}]"))];
                    self.link(&mut out, &i.url, children);
                }
                Node::ImageReference(i) => {
                    self.doc.images += 1;
                    let alt = if i.alt.is_empty() { "image" } else { &i.alt };
                    let children = vec![Inline::Text(format!("[image: {alt}]"))];
                    match self.defs.get(&i.identifier.to_lowercase()).cloned() {
                        Some(url) => self.link(&mut out, &url, children),
                        None => out.extend(children),
                    }
                }
                Node::FootnoteReference(f) => push_text(
                    &mut out,
                    &format!("[{}]", f.label.as_deref().unwrap_or(&f.identifier)),
                ),
                other => {
                    if let Some(c) = other.children() {
                        let inner = self.inlines(c);
                        out.extend(inner);
                    } else {
                        let t = other.to_string();
                        if !t.is_empty() {
                            push_text(&mut out, &t);
                        }
                    }
                }
            }
        }
        out
    }

    fn link(&mut self, out: &mut Vec<Inline>, url: &str, children: Vec<Inline>) {
        match safe_url(url, self.base) {
            Some(url) => out.push(Inline::Link { url, children }),
            None => {
                self.doc.unsafe_links += 1;
                out.extend(children);
            }
        }
    }
}

fn push_text(out: &mut Vec<Inline>, t: &str) {
    if let Some(Inline::Text(prev)) = out.last_mut() {
        prev.push_str(t);
    } else {
        out.push(Inline::Text(t.to_owned()));
    }
}

/// `http(s)` URLs as they are; relative ones against `base`; anything else `None`.
pub fn safe_url(url: &str, base: Option<&str>) -> Option<String> {
    let u = url.trim();
    if u.is_empty() || u.chars().any(|c| c.is_control() || c == ' ') {
        return None;
    }
    let lower = u.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") {
        return Some(u.to_owned());
    }
    // A scheme (`javascript:`, `data:`, `file:`, `mailto:`) or a protocol-relative URL.
    let scheme_end = u.find(':');
    let first_sep = u.find(['/', '?', '#']);
    let has_scheme = matches!((scheme_end, first_sep), (Some(c), None) if c > 0)
        || matches!((scheme_end, first_sep), (Some(c), Some(s)) if c < s);
    if has_scheme || u.starts_with("//") || u.starts_with('\\') {
        return None;
    }
    let base = base?;
    let base = base.trim_end_matches('/');
    if let Some(frag) = u.strip_prefix('#') {
        return Some(format!("{base}/#{frag}"));
    }
    if u.starts_with('/') || u.split('/').any(|seg| seg == "..") {
        return None; // stay inside the version's docs
    }
    Some(format!("{base}/{}", u.trim_start_matches("./")))
}

impl SanitizedDoc {
    /// Plain text (for search and tooltips).
    pub fn plain_text(&self) -> String {
        let mut s = String::new();
        for b in &self.blocks {
            block_text(b, &mut s);
        }
        s.trim_end().to_owned()
    }

    /// Markdown with every HTML-significant character escaped and only safe links, for a
    /// Markdown view (the GUI's component library renders Markdown).
    pub fn to_markdown(&self) -> String {
        let mut s = String::new();
        for (i, b) in self.blocks.iter().enumerate() {
            if i > 0 {
                s.push('\n');
            }
            write_block(b, "", &mut s);
        }
        s
    }
}

fn inline_text(i: &[Inline], s: &mut String) {
    for x in i {
        match x {
            Inline::Text(t) | Inline::Code(t) => s.push_str(t),
            Inline::Emphasis(c) | Inline::Strong(c) | Inline::Strike(c) => inline_text(c, s),
            Inline::Link { children, .. } => inline_text(children, s),
            Inline::Break => s.push('\n'),
        }
    }
}

fn block_text(b: &Block, s: &mut String) {
    match b {
        Block::Heading { inlines, .. } | Block::Paragraph(inlines) => {
            inline_text(inlines, s);
            s.push_str("\n\n");
        }
        Block::Code { text, .. } => {
            s.push_str(text);
            s.push_str("\n\n");
        }
        Block::List { items, .. } => {
            for it in items {
                for b in it {
                    block_text(b, s);
                }
            }
        }
        Block::Quote(bs) => bs.iter().for_each(|b| block_text(b, s)),
        Block::Rule => {}
        Block::Table { rows } => {
            for r in rows {
                for c in r {
                    inline_text(c, s);
                    s.push('\t');
                }
                s.push('\n');
            }
        }
    }
}

fn escape(t: &str, s: &mut String) {
    for c in t.chars() {
        if matches!(
            c,
            '\\' | '`'
                | '*'
                | '_'
                | '{'
                | '}'
                | '['
                | ']'
                | '<'
                | '>'
                | '('
                | ')'
                | '#'
                | '+'
                | '-'
                | '.'
                | '!'
                | '|'
                | '&'
                | '~'
        ) {
            s.push('\\');
        }
        if c == '\n' {
            s.push(' ');
        } else {
            s.push(c);
        }
    }
}

fn write_inlines(i: &[Inline], s: &mut String) {
    for x in i {
        match x {
            Inline::Text(t) => escape(t, s),
            Inline::Code(t) => {
                let n = longest_run(t, '`') + 1;
                let fence = "`".repeat(n);
                let pad = if t.starts_with('`') || t.ends_with('`') {
                    " "
                } else {
                    ""
                };
                let _ = write!(s, "{fence}{pad}{}{pad}{fence}", t.replace('\n', " "));
            }
            Inline::Emphasis(c) => {
                s.push('*');
                write_inlines(c, s);
                s.push('*');
            }
            Inline::Strong(c) => {
                s.push_str("**");
                write_inlines(c, s);
                s.push_str("**");
            }
            Inline::Strike(c) => {
                s.push_str("~~");
                write_inlines(c, s);
                s.push_str("~~");
            }
            Inline::Link { url, children } => {
                s.push('[');
                write_inlines(children, s);
                s.push_str("](<");
                for c in url.chars() {
                    match c {
                        '<' | '>' | ' ' | '\\' => {
                            let _ = write!(s, "%{:02X}", c as u32);
                        }
                        c => s.push(c),
                    }
                }
                s.push_str(">)");
            }
            Inline::Break => s.push_str("\\\n"),
        }
    }
}

fn longest_run(t: &str, ch: char) -> usize {
    let (mut best, mut cur) = (0, 0);
    for c in t.chars() {
        if c == ch {
            cur += 1;
            best = best.max(cur);
        } else {
            cur = 0;
        }
    }
    best
}

fn write_block(b: &Block, prefix: &str, s: &mut String) {
    let line = |s: &mut String, text: &str| {
        s.push_str(prefix);
        s.push_str(text);
        s.push('\n');
    };
    match b {
        Block::Heading { level, inlines } => {
            let mut t = "#".repeat(*level as usize);
            t.push(' ');
            write_inlines(inlines, &mut t);
            line(s, &t);
        }
        Block::Paragraph(inl) => {
            let mut t = String::new();
            write_inlines(inl, &mut t);
            for l in t.split('\n') {
                line(s, l);
            }
        }
        Block::Code { lang, text } => {
            let fence = "`".repeat((longest_run(text, '`') + 1).max(3));
            let lang: String = lang
                .as_deref()
                .unwrap_or("")
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '+'))
                .collect();
            line(s, &format!("{fence}{lang}"));
            for l in text.lines() {
                line(s, l);
            }
            line(s, &fence);
        }
        Block::List {
            ordered,
            start,
            items,
        } => {
            for (k, it) in items.iter().enumerate() {
                let marker = if *ordered {
                    format!("{}. ", *start as usize + k)
                } else {
                    "- ".to_owned()
                };
                let inner_prefix = format!("{prefix}{}", " ".repeat(marker.len()));
                let mut item = String::new();
                for (j, b) in it.iter().enumerate() {
                    if j > 0 {
                        item.push_str(&inner_prefix);
                        item.push('\n');
                    }
                    write_block(b, &inner_prefix, &mut item);
                }
                // The first line carries the marker instead of the indentation.
                let first = item
                    .strip_prefix(inner_prefix.as_str())
                    .unwrap_or(&item)
                    .to_owned();
                s.push_str(prefix);
                s.push_str(&marker);
                if first.is_empty() {
                    s.push('\n');
                } else {
                    s.push_str(&first);
                }
            }
        }
        Block::Quote(bs) => {
            let p = format!("{prefix}> ");
            for (j, b) in bs.iter().enumerate() {
                if j > 0 {
                    s.push_str(p.trim_end());
                    s.push('\n');
                }
                write_block(b, &p, s);
            }
        }
        Block::Rule => line(s, "---"),
        Block::Table { rows } => {
            for (k, r) in rows.iter().enumerate() {
                let mut t = String::from("|");
                for c in r {
                    t.push(' ');
                    write_inlines(c, &mut t);
                    t.push_str(" |");
                }
                line(s, &t);
                if k == 0 {
                    let mut sep = String::from("|");
                    for _ in r {
                        sep.push_str(" --- |");
                    }
                    line(s, &sep);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "https://jason.hexdocs.pm/1.4.5/";

    #[test]
    fn keeps_structure() {
        let d = sanitize(
            "# Title\n\nSome *text* with `code` and [docs](Jason.html#encode/2).\n\n```elixir\nJason.encode!(%{a: 1})\n```\n\n- one\n- two\n",
            Some(BASE),
        );
        assert_eq!(d.blocks.len(), 4);
        assert!(matches!(&d.blocks[0], Block::Heading { level: 1, .. }));
        let Block::Paragraph(p) = &d.blocks[1] else {
            panic!()
        };
        assert!(p.contains(&Inline::Link {
            url: "https://jason.hexdocs.pm/1.4.5/Jason.html#encode/2".into(),
            children: vec![Inline::Text("docs".into())]
        }));
        assert!(matches!(&d.blocks[2], Block::Code { lang: Some(l), .. } if l == "elixir"));
        assert!(
            matches!(&d.blocks[3], Block::List { ordered: false, items, .. } if items.len() == 2)
        );
    }

    #[test]
    fn drops_html_and_unsafe_links() {
        let d = sanitize(
            "<script>alert(1)</script>\n\nHi <img src=x onerror=alert(1)> [x](javascript:alert(1)) [y](data:text/html,1) [z](//evil.example/) [w](../../other/) ![logo](https://example.com/l.png)\n",
            Some(BASE),
        );
        assert!(d.dropped_html >= 2, "{d:?}");
        assert_eq!(d.unsafe_links, 4);
        assert_eq!(d.images, 1);
        let md = d.to_markdown();
        assert!(!md.contains("<script"), "{md}");
        assert!(!md.contains("<img"), "{md}");
        assert!(!md.contains("javascript:"), "{md}");
        assert!(md.contains("https://example.com/l.png"), "{md}");
        // Re-parsing the re-serialized Markdown yields no HTML at all.
        let again = sanitize(&md, Some(BASE));
        assert_eq!(again.dropped_html, 0);
        assert_eq!(again.unsafe_links, 0);
    }

    #[test]
    fn escaped_markdown_round_trips_text() {
        let src = "Use `a < b` and 1 < 2 & <b>bold</b> **ok** _it_\n\n> quote\n\n1. a\n2. b\n\n| a | b |\n|---|---|\n| 1 | 2 |\n";
        let d = sanitize(src, None);
        let md = d.to_markdown();
        let again = sanitize(&md, None);
        assert_eq!(again.plain_text(), d.plain_text(), "{md}");
        assert_eq!(again.blocks, d.blocks, "{md}");
    }

    #[test]
    fn relative_links_need_a_base() {
        assert_eq!(safe_url("Jason.html", None), None);
        assert_eq!(
            safe_url("#summary", Some(BASE)).as_deref(),
            Some("https://jason.hexdocs.pm/1.4.5/#summary")
        );
        assert_eq!(safe_url("/abs", Some(BASE)), None);
        assert_eq!(safe_url("mailto:a@b", Some(BASE)), None);
        assert_eq!(
            safe_url("HTTPS://x.example/a", None).as_deref(),
            Some("HTTPS://x.example/a")
        );
    }
}
