//! Verified routes (C-23; ADR 0896): `~p"/path"` uses found by a byte scan, and matching a
//! use to the routes it can mean.
//!
//! The scan works on `.ex`, `.exs` and `.heex` text alike (a `~p` inside a HEEx attribute
//! is the same bytes), so it needs no parse. A sigil inside a comment or a string is found
//! too; that is rare and harmless for navigation.

use memchr::memmem;

use crate::span::Pos;

/// One `~p` use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedUse {
    /// The path as written, query string included (`/products/#{p.id}?page=2`).
    pub written: String,
    /// Where the `~p` starts.
    pub at: Pos,
    /// Byte range of the whole sigil in the file.
    pub bytes: (u32, u32),
}

/// A segment of a written path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Seg<'a> {
    Lit(&'a str),
    /// Contains an interpolation.
    Dynamic,
}

/// Finds every `~p` sigil in `src` (delimiters `"`, `'`, `"""`, `(`, `[`, `{`, `<`, `|`,
/// `/`).
pub fn scan(src: &[u8], out: &mut Vec<VerifiedUse>) {
    let mut line_starts: Vec<u32> = Vec::new();
    let finder = memmem::Finder::new(b"~p");
    for at in finder.find_iter(src) {
        let Some(&open) = src.get(at + 2) else {
            continue;
        };
        let close = match open {
            b'"' => b'"',
            b'\'' => b'\'',
            b'(' => b')',
            b'[' => b']',
            b'{' => b'}',
            b'<' => b'>',
            b'|' => b'|',
            b'/' => b'/',
            _ => continue,
        };
        // An identifier ending in `~p`? (`a~p` is not a sigil; `~` can't end a name anyway.)
        let heredoc = open == b'"' && src.get(at + 3..at + 5) == Some(b"\"\"");
        let start = if heredoc { at + 5 } else { at + 3 };
        let Some((content_end, end)) = find_close(src, start, close, heredoc) else {
            continue;
        };
        let Ok(written) = std::str::from_utf8(&src[start..content_end]) else {
            continue;
        };
        if line_starts.is_empty() {
            line_starts.push(0);
            for i in memchr::memchr_iter(b'\n', src) {
                line_starts.push(i as u32 + 1);
            }
        }
        let line = line_starts.partition_point(|&s| s as usize <= at) - 1;
        out.push(VerifiedUse {
            written: written.trim().to_owned(),
            at: Pos::new(line as u32, (at as u32) - line_starts[line]),
            bytes: (at as u32, end as u32),
        });
    }
}

/// End of a sigil's content (exclusive) and of the sigil, honouring `\` escapes and
/// `#{…}` interpolation (which may contain the delimiter).
fn find_close(src: &[u8], mut i: usize, close: u8, heredoc: bool) -> Option<(usize, usize)> {
    let limit = (i + 4096).min(src.len());
    while i < limit {
        match src[i] {
            b'\\' => i += 2,
            b'#' if src.get(i + 1) == Some(&b'{') => {
                let mut depth = 0u32;
                while i < limit {
                    match src[i] {
                        b'{' => depth += 1,
                        b'}' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    i += 1;
                }
                i += 1;
            }
            b'\n' if !heredoc => return None,
            c if c == close => {
                if heredoc {
                    if src.get(i..i + 3) == Some(b"\"\"\"") {
                        return Some((i, i + 3));
                    }
                    i += 1;
                    continue;
                }
                return Some((i, i + 1));
            }
            _ => i += 1,
        }
    }
    None
}

fn split(written: &str) -> Vec<Seg<'_>> {
    // Query string and fragment are not part of the route (an interpolated `?#{q}` too).
    let mut end = written.len();
    let b = written.as_bytes();
    let mut depth = 0u32;
    for (i, &c) in b.iter().enumerate() {
        match c {
            b'{' if i > 0 && b[i - 1] == b'#' => depth += 1,
            b'}' if depth > 0 => depth -= 1,
            b'?' | b'#' if depth == 0 && !(c == b'#' && b.get(i + 1) == Some(&b'{')) => {
                end = i;
                break;
            }
            _ => {}
        }
    }
    let path = &written[..end];
    // Split on `/` outside interpolations.
    let mut segs = Vec::new();
    let mut start = 0;
    let mut depth = 0u32;
    let pb = path.as_bytes();
    for i in 0..=pb.len() {
        let c = pb.get(i).copied();
        match c {
            Some(b'{') if i > 0 && pb[i - 1] == b'#' => depth += 1,
            Some(b'}') if depth > 0 => depth -= 1,
            Some(b'/') | None if depth == 0 => {
                let s = &path[start..i];
                if !s.is_empty() {
                    segs.push(if s.contains("#{") {
                        Seg::Dynamic
                    } else {
                        Seg::Lit(s)
                    });
                }
                start = i + 1;
            }
            _ => {}
        }
    }
    segs
}

/// How well a written path matches a route path: `None` if it can't, otherwise a score
/// (higher is better: literal segments matching literally count most).
pub fn match_score(written: &str, route: &str) -> Option<u32> {
    let w = split(written);
    let r: Vec<&str> = route.split('/').filter(|s| !s.is_empty()).collect();
    score(&w, &r)
}

fn score(w: &[Seg<'_>], r: &[&str]) -> Option<u32> {
    let mut total = 1u32;
    let mut i = 0;
    for rs in r {
        if rs.starts_with('*') {
            // A glob takes the rest (at least nothing).
            return Some(total);
        }
        let ws = w.get(i)?;
        let is_param = rs.starts_with(':');
        match ws {
            Seg::Lit(l) if !is_param => {
                if l != rs {
                    return None;
                }
                total += 4;
            }
            Seg::Lit(_) => total += 1,
            Seg::Dynamic if is_param => total += 2,
            Seg::Dynamic => {}
        }
        i += 1;
    }
    (i == w.len()).then_some(total)
}

/// For each written path, the indices of the route paths it best matches (ties kept).
/// Splits every path once: `written.len() × routes.len()` segment comparisons.
pub fn best_matches(written: &[&str], routes: &[&str]) -> Vec<Vec<u32>> {
    let rsegs: Vec<Vec<&str>> = routes
        .iter()
        .map(|r| r.split('/').filter(|s| !s.is_empty()).collect())
        .collect();
    written
        .iter()
        .map(|w| {
            let ws = split(w);
            let mut best = 0u32;
            let mut hits: Vec<u32> = Vec::new();
            for (i, r) in rsegs.iter().enumerate() {
                let Some(sc) = score(&ws, r) else { continue };
                if sc > best {
                    best = sc;
                    hits.clear();
                }
                if sc == best {
                    hits.push(i as u32);
                }
            }
            hits
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uses(src: &str) -> Vec<String> {
        let mut out = Vec::new();
        scan(src.as_bytes(), &mut out);
        out.into_iter().map(|u| u.written).collect()
    }

    #[test]
    fn finds_sigils_with_interpolation_and_delimiters() {
        let src = r#"
        a = ~p"/products/#{p.id}?q=#{"x"}"
        <.link navigate={~p"/live/products"}>x</.link>
        b = ~p'/single'
        c = ~p(/paren)
        "#;
        assert_eq!(
            uses(src),
            [
                "/products/#{p.id}?q=#{\"x\"}",
                "/live/products",
                "/single",
                "/paren"
            ]
        );
        let mut out = Vec::new();
        scan(src.as_bytes(), &mut out);
        assert_eq!(out[0].at, Pos::new(1, 12));
    }

    #[test]
    fn matches_literals_params_and_globs() {
        assert!(match_score("/products", "/products").is_some());
        assert!(match_score("/products/#{p}", "/products/:id").is_some());
        assert!(match_score("/products/new", "/products/:id").is_some());
        assert!(
            match_score("/products/new", "/products/new").unwrap()
                > match_score("/products/new", "/products/:id").unwrap()
        );
        assert!(match_score("/products/#{p}/edit", "/products/:id").is_none());
        assert!(match_score("/api/anything/here", "/api/*path").is_some());
        assert!(match_score("/products?page=2", "/products").is_some());
        assert!(match_score("/", "/").is_some());
        assert!(match_score("/x", "/").is_none());
        assert!(match_score("/orders", "/products").is_none());
    }
}
