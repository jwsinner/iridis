//! HEEx component calls (C-23; ADR 0897): a small lexer for `<.name …>`, `<Mod.name …>`
//! and `<:slot …>` tags, the completion context at a cursor, and Phoenix's own call checks
//! (undefined attribute, missing required attribute or slot, undefined slot), run against
//! the declarations the index read.
//!
//! The lexer skips EEx tags (`<% … %>`), comments, quoted values and `{…}` expressions, so a
//! `>` inside an attribute expression doesn't end a tag. It works on byte ranges of a
//! `.heex` file or of a `~H` sigil's content.

use super::module::{Attr, Component};

/// What a tag names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TagName {
    /// `<.button>`: a local or imported function component.
    Local(String),
    /// `<ShopWeb.Layouts.app>`: (module as written, function).
    Remote(String, String),
    /// `<:col>`: a slot of the enclosing component.
    Slot(String),
}

impl TagName {
    /// The function or slot name.
    pub fn name(&self) -> &str {
        match self {
            TagName::Local(n) | TagName::Remote(_, n) | TagName::Slot(n) => n,
        }
    }
}

/// An attribute written on a tag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttrUse {
    /// Name (`navigate`, `phx-click`, `:if`).
    pub name: String,
    /// Byte range of the name.
    pub range: (u32, u32),
    /// Literal value (`label="Name"`), if it is one.
    pub literal: Option<String>,
}

/// One component or slot tag (opening or self-closing).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tag {
    /// What the tag names.
    pub name: TagName,
    /// Byte range of the name after `<` (`.button`, `Layouts.app`, `:col`).
    pub name_range: (u32, u32),
    /// Byte of `<`.
    pub start: u32,
    /// Byte after `>` (or the range end if unterminated).
    pub end: u32,
    /// `/>`.
    pub self_closing: bool,
    /// Ended before `>`.
    pub unterminated: bool,
    /// Attributes, in order.
    pub attrs: Vec<AttrUse>,
    /// Has a `{…}` spread of dynamic attributes (Phoenix's "root" attributes).
    pub spread: bool,
    /// For a component: its slot tags (indices into the tag list).
    pub slots: Vec<u32>,
    /// For a component: it has content outside slot tags (an `inner_block`).
    pub has_inner: bool,
    /// For a slot: the enclosing component's index.
    pub parent: Option<u32>,
}

fn is_ident_start(c: u8) -> bool {
    c.is_ascii_lowercase() || c == b'_'
}

fn is_ident(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'?' || c == b'!'
}

/// Skips a `{…}` expression starting at `i` (on the `{`); returns the index after `}`.
fn skip_braces(src: &[u8], mut i: usize, end: usize) -> usize {
    let mut depth = 0u32;
    while i < end {
        match src[i] {
            b'{' => depth += 1,
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return i + 1;
                }
            }
            q @ (b'"' | b'\'') => {
                i += 1;
                while i < end && src[i] != q {
                    if src[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    end
}

/// Reads a tag name after `<` at `i`. Returns the name and the index after it.
fn read_name(src: &[u8], i: usize, end: usize) -> Option<(TagName, usize)> {
    let c = *src.get(i)?;
    if c == b'.' || c == b':' {
        let s = i + 1;
        let mut j = s;
        if j >= end || !is_ident_start(src[j]) {
            return None;
        }
        while j < end && is_ident(src[j]) {
            j += 1;
        }
        let name = std::str::from_utf8(&src[s..j]).ok()?.to_owned();
        return Some((
            if c == b'.' {
                TagName::Local(name)
            } else {
                TagName::Slot(name)
            },
            j,
        ));
    }
    if c.is_ascii_uppercase() {
        // Alias segments, then `.function`.
        let mut j = i;
        let mut last_dot = None;
        while j < end && (src[j].is_ascii_alphanumeric() || src[j] == b'_' || src[j] == b'.') {
            if src[j] == b'.' {
                last_dot = Some(j);
            }
            j += 1;
        }
        let d = last_dot?;
        let module = std::str::from_utf8(&src[i..d]).ok()?;
        let fun = std::str::from_utf8(&src[d + 1..j]).ok()?;
        if fun.is_empty() || !is_ident_start(fun.as_bytes()[0]) {
            return None;
        }
        return Some((TagName::Remote(module.to_owned(), fun.to_owned()), j));
    }
    None
}

/// Lexes a tag's attributes from `i` (after its name). Returns the tag's end state.
fn read_attrs(src: &[u8], mut i: usize, end: usize, tag: &mut Tag) -> usize {
    loop {
        while i < end && src[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= end {
            tag.unterminated = true;
            return end;
        }
        match src[i] {
            b'>' => return i + 1,
            b'/' if src.get(i + 1) == Some(&b'>') => {
                tag.self_closing = true;
                return i + 2;
            }
            b'{' => {
                tag.spread = true;
                i = skip_braces(src, i, end);
            }
            b'<' => {
                // A new tag before this one closed: treat it as unterminated.
                tag.unterminated = true;
                return i;
            }
            _ => {
                let s = i;
                while i < end
                    && !src[i].is_ascii_whitespace()
                    && !matches!(src[i], b'=' | b'>' | b'{' | b'<')
                    && !(src[i] == b'/' && src.get(i + 1) == Some(&b'>'))
                {
                    i += 1;
                }
                let name = String::from_utf8_lossy(&src[s..i]).into_owned();
                let mut literal = None;
                let mut j = i;
                while j < end && src[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < end && src[j] == b'=' {
                    j += 1;
                    while j < end && src[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    if j < end {
                        match src[j] {
                            q @ (b'"' | b'\'') => {
                                let vs = j + 1;
                                j = vs;
                                while j < end && src[j] != q {
                                    j += 1;
                                }
                                literal = Some(String::from_utf8_lossy(&src[vs..j]).into_owned());
                                j = (j + 1).min(end);
                            }
                            b'{' => j = skip_braces(src, j, end),
                            _ => {
                                while j < end && !src[j].is_ascii_whitespace() && src[j] != b'>' {
                                    j += 1;
                                }
                            }
                        }
                    }
                    i = j;
                }
                if s == i {
                    i += 1;
                    continue;
                }
                tag.attrs.push(AttrUse {
                    name,
                    range: (s as u32, (s + (tag_name_len(&src[s..]))) as u32),
                    literal,
                });
            }
        }
    }
}

fn tag_name_len(b: &[u8]) -> usize {
    b.iter()
        .position(|&c| c.is_ascii_whitespace() || matches!(c, b'=' | b'>' | b'{' | b'<' | b'/'))
        .unwrap_or(b.len())
}

/// Lexes component and slot tags in `src[start..end]`, linking slots to their component
/// and noting inner content.
pub fn tags(src: &[u8], start: usize, end: usize) -> Vec<Tag> {
    lex(src, start, end).0
}

/// [`tags`], plus the tags still open at `end` (indices, innermost last).
fn lex(src: &[u8], start: usize, end: usize) -> (Vec<Tag>, Vec<u32>) {
    let end = end.min(src.len());
    let mut out: Vec<Tag> = Vec::new();
    // Open component/slot tags (indices), innermost last.
    let mut stack: Vec<u32> = Vec::new();
    let mut i = start;
    let mark_content = |out: &mut Vec<Tag>, stack: &[u32]| {
        if let Some(&top) = stack.last() {
            let t = &mut out[top as usize];
            if !matches!(t.name, TagName::Slot(_)) {
                t.has_inner = true;
            }
        }
    };
    while i < end {
        let c = src[i];
        if c == b'{' {
            mark_content(&mut out, &stack);
            i = skip_braces(src, i, end);
            continue;
        }
        if c != b'<' {
            if !c.is_ascii_whitespace() {
                mark_content(&mut out, &stack);
            }
            i += 1;
            continue;
        }
        // EEx and comments.
        if src.get(i + 1) == Some(&b'%') {
            mark_content(&mut out, &stack);
            i = find(src, i + 2, end, b"%>").map_or(end, |e| e + 2);
            continue;
        }
        if src.get(i + 1..i + 4) == Some(b"!--") {
            i = find(src, i + 4, end, b"-->").map_or(end, |e| e + 3);
            continue;
        }
        if src.get(i + 1) == Some(&b'/') {
            // Closing tag.
            let close = read_name(src, i + 2, end);
            let after = src[i..end]
                .iter()
                .position(|&b| b == b'>')
                .map_or(end, |p| i + p + 1);
            match close {
                Some((name, _)) => {
                    if let Some(p) = stack.iter().rposition(|&t| out[t as usize].name == name) {
                        stack.truncate(p);
                    }
                }
                None => mark_content(&mut out, &stack),
            }
            i = after;
            continue;
        }
        match read_name(src, i + 1, end) {
            Some((name, after_name)) => {
                let is_slot = matches!(name, TagName::Slot(_));
                if !is_slot {
                    mark_content(&mut out, &stack);
                }
                let mut tag = Tag {
                    name,
                    name_range: (i as u32 + 1, after_name as u32),
                    start: i as u32,
                    end: 0,
                    self_closing: false,
                    unterminated: false,
                    attrs: Vec::new(),
                    spread: false,
                    slots: Vec::new(),
                    has_inner: false,
                    parent: None,
                };
                let next = read_attrs(src, after_name, end, &mut tag);
                tag.end = next as u32;
                let idx = out.len() as u32;
                if is_slot {
                    let parent = stack
                        .iter()
                        .rev()
                        .copied()
                        .find(|&t| !matches!(out[t as usize].name, TagName::Slot(_)));
                    tag.parent = parent;
                    if let Some(p) = parent {
                        out[p as usize].slots.push(idx);
                    }
                }
                let open = !tag.self_closing && !tag.unterminated;
                out.push(tag);
                if open {
                    stack.push(idx);
                }
                i = next.max(i + 1);
            }
            None => {
                // An HTML tag: content of the enclosing component; skip its attributes.
                mark_content(&mut out, &stack);
                let mut dummy = Tag {
                    name: TagName::Local(String::new()),
                    name_range: (0, 0),
                    start: 0,
                    end: 0,
                    self_closing: false,
                    unterminated: false,
                    attrs: Vec::new(),
                    spread: false,
                    slots: Vec::new(),
                    has_inner: false,
                    parent: None,
                };
                let mut j = i + 1;
                while j < end && (src[j].is_ascii_alphanumeric() || src[j] == b'-') {
                    j += 1;
                }
                let next = read_attrs(src, j, end, &mut dummy);
                i = next.max(i + 1);
            }
        }
    }
    (out, stack)
}

fn find(src: &[u8], from: usize, end: usize, pat: &[u8]) -> Option<usize> {
    memchr::memmem::find(src.get(from..end)?, pat).map(|p| from + p)
}

/// What a cursor inside HEEx can complete.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Context {
    /// After `<.` or `<Mod.`: a component name (`module` as written for remote calls).
    Component {
        /// The module part as written (`Layouts`), for `<Mod.`.
        module: Option<String>,
        /// What is typed of the name.
        prefix: String,
        /// Byte where the name starts.
        start: u32,
    },
    /// An attribute name inside a component or slot tag. For a slot, `component` is the
    /// enclosing component.
    Attr {
        /// The tag being written.
        tag: TagName,
        /// For a slot tag, the enclosing component.
        component: Option<TagName>,
        /// What is typed of the name.
        prefix: String,
        /// Byte where the name starts.
        start: u32,
        /// Attributes already on the tag.
        present: Vec<String>,
    },
    /// After `<:`: a slot of the enclosing component.
    Slot {
        /// The enclosing component, if found.
        component: Option<TagName>,
        /// What is typed of the name.
        prefix: String,
        /// Byte where the name starts.
        start: u32,
    },
}

/// The completion context at byte `at` of `src`, for HEEx in `src[start..end]`. Looks back
/// at most 64 KiB for the enclosing tags.
pub fn context_at(src: &[u8], start: usize, end: usize, at: usize) -> Option<Context> {
    if at < start || at > end || at > src.len() {
        return None;
    }
    // The word being typed.
    let mut w = at;
    while w > start && (is_ident(src[w - 1]) || src[w - 1] == b'-') {
        w -= 1;
    }
    let prefix = String::from_utf8_lossy(&src[w..at]).into_owned();
    let before = if w > start { src[w - 1] } else { 0 };
    let from = start.max(at.saturating_sub(64 * 1024));
    if before == b'.' || before == b':' {
        // `<.`, `<:` or `<Mod.`
        let mut k = w - 1;
        if before == b'.' {
            while k > start
                && (src[k - 1].is_ascii_alphanumeric() || src[k - 1] == b'.' || src[k - 1] == b'_')
            {
                k -= 1;
            }
        }
        if k > start && src[k - 1] == b'<' {
            let lt = k - 1;
            if before == b':' {
                let (ts, open) = lex(src, from.min(lt), lt);
                return Some(Context::Slot {
                    component: innermost_component(&ts, &open),
                    prefix,
                    start: w as u32,
                });
            }
            let module = (k < w - 1).then(|| String::from_utf8_lossy(&src[k..w - 1]).into_owned());
            if module
                .as_deref()
                .is_some_and(|m| !m.as_bytes()[0].is_ascii_uppercase())
            {
                return None;
            }
            return Some(Context::Component {
                module,
                prefix,
                start: w as u32,
            });
        }
        return None;
    }
    if !before.is_ascii_whitespace() {
        return None;
    }
    // Inside a tag that is still open at the word: an attribute name.
    let (ts, open) = lex(src, from, w);
    let last = ts.last()?;
    if !last.unterminated || last.end as usize != w {
        return None;
    }
    let component = match last.name {
        TagName::Slot(_) => last.parent.map(|p| ts[p as usize].name.clone()),
        _ => None,
    };
    let _ = open;
    Some(Context::Attr {
        tag: last.name.clone(),
        component,
        prefix,
        start: w as u32,
        present: last.attrs.iter().map(|a| a.name.clone()).collect(),
    })
}

fn innermost_component(tags: &[Tag], open: &[u32]) -> Option<TagName> {
    open.iter()
        .rev()
        .map(|&i| &tags[i as usize])
        .find(|t| !matches!(t.name, TagName::Slot(_)))
        .map(|t| t.name.clone())
}

/// A problem with a component call, worded as Phoenix words its compile warning.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// Byte range to underline.
    pub range: (u32, u32),
    /// Phoenix's wording.
    pub message: String,
    /// Stable code (`undefined-attribute`, `missing-attribute`, `missing-slot`,
    /// `undefined-slot`).
    pub code: &'static str,
}

/// Phoenix's global attribute prefixes and names (`Phoenix.Component.Declarative`).
const GLOBAL_PREFIXES: &[&str] = &["phx-", "aria-", "data-"];
const GLOBALS: &[&str] = &[
    "accesskey",
    "anchor",
    "autocapitalize",
    "autocorrect",
    "autofocus",
    "class",
    "contenteditable",
    "dir",
    "draggable",
    "enterkeyhint",
    "exportparts",
    "hidden",
    "id",
    "inert",
    "inputmode",
    "is",
    "itemid",
    "itemprop",
    "itemref",
    "itemscope",
    "itemtype",
    "lang",
    "nonce",
    "onabort",
    "onautocomplete",
    "onautocompleteerror",
    "onblur",
    "oncancel",
    "oncanplay",
    "oncanplaythrough",
    "onchange",
    "onclick",
    "onclose",
    "oncontextmenu",
    "oncuechange",
    "ondblclick",
    "ondrag",
    "ondragend",
    "ondragenter",
    "ondragleave",
    "ondragover",
    "ondragstart",
    "ondrop",
    "ondurationchange",
    "onemptied",
    "onended",
    "onerror",
    "onfocus",
    "oninput",
    "oninvalid",
    "onkeydown",
    "onkeypress",
    "onkeyup",
    "onload",
    "onloadeddata",
    "onloadedmetadata",
    "onloadstart",
    "onmousedown",
    "onmouseenter",
    "onmouseleave",
    "onmousemove",
    "onmouseout",
    "onmouseover",
    "onmouseup",
    "onmousewheel",
    "onpause",
    "onplay",
    "onplaying",
    "onprogress",
    "onratechange",
    "onreset",
    "onresize",
    "onscroll",
    "onseeked",
    "onseeking",
    "onselect",
    "onshow",
    "onsort",
    "onstalled",
    "onsubmit",
    "onsuspend",
    "ontimeupdate",
    "ontoggle",
    "onvolumechange",
    "onwaiting",
    "part",
    "popover",
    "role",
    "slot",
    "spellcheck",
    "style",
    "tabindex",
    "title",
    "translate",
    "virtualkeyboardpolicy",
    "writingsuggestions",
    "xml:base",
    "xml:lang",
];

/// True if a `:global` attribute accepts `name`.
pub fn is_global(name: &str, global: &Attr) -> bool {
    GLOBAL_PREFIXES.iter().any(|p| name.starts_with(p))
        || GLOBALS.contains(&name)
        || global.include.iter().any(|i| i == name)
}

/// The global attribute names (for completion).
pub fn global_names() -> &'static [&'static str] {
    GLOBALS
}

fn msg(parts: &[&str]) -> String {
    let mut s = String::new();
    for p in parts {
        s.push_str(p);
    }
    s
}

/// Checks the calls in `tags` against their components. `resolve` maps a component tag
/// to its declaration and display name (`ShopWeb.CoreComponents.input/1`); calls it can't
/// resolve, and components that declare nothing, are not checked (as in Phoenix).
pub fn check<'c>(
    tags: &[Tag],
    mut resolve: impl FnMut(&TagName) -> Option<(&'c Component, String)>,
    out: &mut Vec<Problem>,
) {
    for t in tags {
        if matches!(t.name, TagName::Slot(_)) || t.unterminated {
            continue;
        }
        let Some((c, fa)) = resolve(&t.name) else {
            continue;
        };
        if !c.declared() {
            continue;
        }
        let global = c.global();
        for a in &c.attrs {
            if a.required
                && !a.is_global()
                && !t.spread
                && !t.attrs.iter().any(|u| u.name == a.name)
            {
                out.push(Problem {
                    range: t.name_range,
                    message: msg(&[
                        "missing required attribute \"",
                        &a.name,
                        "\" for component ",
                        &fa,
                    ]),
                    code: "missing-attribute",
                });
            }
        }
        for u in &t.attrs {
            if u.name.starts_with(':') {
                continue;
            }
            match c.attrs.iter().find(|a| a.name == u.name) {
                Some(a) if a.is_global() => out.push(Problem {
                    range: u.range,
                    message: msg(&[
                        "global attribute \"",
                        &u.name,
                        "\" in component ",
                        &fa,
                        " may not be provided directly",
                    ]),
                    code: "undefined-attribute",
                }),
                Some(_) => {}
                None if global.is_some_and(|g| is_global(&u.name, g)) => {}
                None => out.push(Problem {
                    range: u.range,
                    message: msg(&["undefined attribute \"", &u.name, "\" for component ", &fa]),
                    code: "undefined-attribute",
                }),
            }
        }
        // Slots.
        for s in &c.slots {
            let given: Vec<&Tag> = t
                .slots
                .iter()
                .map(|&i| &tags[i as usize])
                .filter(|st| st.name.name() == s.name)
                .collect();
            // Phoenix passes `inner_block` for every tag with a closing tag, even an
            // empty or slots-only one (`TagEngine.Compiler.build_component_assigns`).
            let present = if s.name == "inner_block" {
                !t.self_closing
            } else {
                !given.is_empty()
            };
            if s.required && !present {
                out.push(Problem {
                    range: t.name_range,
                    message: msg(&[
                        "missing required slot \"",
                        &s.name,
                        "\" for component ",
                        &fa,
                    ]),
                    code: "missing-slot",
                });
            }
            for st in given {
                for sa in &s.attrs {
                    if sa.required && !st.spread && !st.attrs.iter().any(|u| u.name == sa.name) {
                        out.push(Problem {
                            range: st.name_range,
                            message: msg(&[
                                "missing required attribute \"",
                                &sa.name,
                                "\" in slot \"",
                                &s.name,
                                "\" for component ",
                                &fa,
                            ]),
                            code: "missing-attribute",
                        });
                    }
                }
                if !s.attrs.is_empty() {
                    for u in &st.attrs {
                        if u.name.starts_with(':') || u.name == "inner_block" {
                            continue;
                        }
                        if !s.attrs.iter().any(|a| a.name == u.name) {
                            out.push(Problem {
                                range: u.range,
                                message: msg(&[
                                    "undefined attribute \"",
                                    &u.name,
                                    "\" in slot \"",
                                    &s.name,
                                    "\" for component ",
                                    &fa,
                                ]),
                                code: "undefined-attribute",
                            });
                        }
                    }
                }
            }
        }
        for &si in &t.slots {
            let st = &tags[si as usize];
            let name = st.name.name();
            if name != "inner_block" && !c.slots.iter().any(|s| s.name == name) {
                out.push(Problem {
                    range: st.name_range,
                    message: msg(&["undefined slot \"", name, "\" for component ", &fa]),
                    code: "undefined-slot",
                });
            }
        }
    }
}

/// The HEEx parts of a source: all of it for a `.heex` template, else the content of each
/// `~H` sigil (heredoc or single-line), as byte ranges. A byte scan, no parse.
pub fn regions(src: &[u8], template: bool) -> Vec<(usize, usize)> {
    if template {
        return vec![(0, src.len())];
    }
    let mut out = Vec::new();
    for at in memchr::memmem::find_iter(src, b"~H") {
        let open = at + 2;
        match src.get(open) {
            Some(b'"') if src.get(open..open + 3) == Some(b"\"\"\"") => {
                let start = open + 3;
                if let Some(e) = memchr::memmem::find(&src[start..], b"\"\"\"") {
                    out.push((start, start + e));
                }
            }
            Some(&q @ (b'"' | b'\'' | b'(' | b'[' | b'{' | b'<' | b'|' | b'/')) => {
                let close = match q {
                    b'(' => b')',
                    b'[' => b']',
                    b'{' => b'}',
                    b'<' => b'>',
                    c => c,
                };
                let start = open + 1;
                let mut i = start;
                while i < src.len() && src[i] != close && src[i] != b'\n' {
                    if src[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
                if i < src.len() && src[i] == close {
                    out.push((start, i));
                }
            }
            _ => {}
        }
    }
    out
}

/// The component or slot tag name at byte `at` (the cursor on `.button`, `Layouts.app` or
/// `:col` after `<` or `</`), with the name's byte range.
pub fn tag_name_at(
    src: &[u8],
    start: usize,
    end: usize,
    at: usize,
) -> Option<(TagName, (u32, u32))> {
    if at < start || at > end {
        return None;
    }
    let mut s = at.min(src.len());
    while s > start
        && (src[s - 1].is_ascii_alphanumeric()
            || matches!(src[s - 1], b'_' | b'.' | b':' | b'?' | b'!'))
    {
        s -= 1;
    }
    if s == start || !(src[s - 1] == b'<' || (src[s - 1] == b'/' && s >= 2 && src[s - 2] == b'<')) {
        return None;
    }
    let (name, after) = read_name(src, s, end)?;
    (at <= after).then_some((name, (s as u32, after as u32)))
}

/// The tags of `src[start..end]` with the one holding byte `at`, and the open tags there
/// (innermost last): for the slot or attribute under the cursor.
pub fn tags_around(
    src: &[u8],
    start: usize,
    end: usize,
    at: usize,
) -> (Vec<Tag>, Option<usize>, Vec<u32>) {
    let (all, _) = lex(src, start, end);
    let (_, open) = lex(src, start, at.min(end));
    let hit = all
        .iter()
        .position(|t| (t.start as usize) <= at && at < t.end as usize);
    (all, hit, open)
}

/// The innermost component among the open tags (`open` from [`tags_around`]).
pub fn enclosing(tags: &[Tag], open: &[u32]) -> Option<TagName> {
    innermost_component(tags, open)
}
