//! What one line looks like (O-01; ADR 0792): Logger headers, the starts of compiler and
//! test output, box-drawn snippets. Pure functions over one line; no allocation.

use crate::entry::Level;

/// A Logger line's head: `05:41:40.208 request_id=GPP… [error] message`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    /// Time of day in milliseconds, when printed.
    pub time: Option<u32>,
    /// The metadata text (`request_id=… mfa=…`) as a byte range.
    pub meta: (usize, usize),
    /// The level.
    pub level: Level,
    /// Where the message starts.
    pub msg: usize,
}

impl Header {
    /// The `request_id` metadata value, if printed.
    pub fn request_id<'a>(&self, line: &'a str) -> Option<&'a str> {
        meta_value(&line[self.meta.0..self.meta.1], "request_id")
    }
}

/// The value of `key=` in a metadata text.
pub fn meta_value<'a>(meta: &'a str, key: &str) -> Option<&'a str> {
    meta.split(' ')
        .find_map(|kv| kv.strip_prefix(key)?.strip_prefix('='))
}

fn two(b: &[u8], i: usize) -> Option<u32> {
    let (a, c) = (*b.get(i)?, *b.get(i + 1)?);
    (a.is_ascii_digit() && c.is_ascii_digit())
        .then(|| u32::from(a - b'0') * 10 + u32::from(c - b'0'))
}

/// Parses `HH:MM:SS.mmm ` at `i`; returns (ms, end).
fn time_at(b: &[u8], i: usize) -> Option<(u32, usize)> {
    let h = two(b, i)?;
    (b.get(i + 2) == Some(&b':')).then_some(())?;
    let m = two(b, i + 3)?;
    (b.get(i + 5) == Some(&b':')).then_some(())?;
    let s = two(b, i + 6)?;
    let mut j = i + 8;
    let mut ms = 0;
    if b.get(j) == Some(&b'.') {
        let start = j + 1;
        j = start;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        let digits = &b[start..j];
        if digits.is_empty() {
            return None;
        }
        for (k, d) in digits.iter().take(3).enumerate() {
            ms += u32::from(d - b'0') * [100, 10, 1][k];
        }
    }
    Some((((h * 60 + m) * 60 + s) * 1000 + ms, j))
}

/// Parses a Logger header (Elixir's default `$time $metadata[$level] $message` and its
/// variants with a date or without the time). `None` for any other line.
pub fn header(line: &str) -> Option<Header> {
    let b = line.as_bytes();
    let mut i = 0;
    let mut time = None;
    // Optional date.
    if b.len() > 11
        && b[4] == b'-'
        && b[7] == b'-'
        && b[10] == b' '
        && b[..4].iter().all(u8::is_ascii_digit)
    {
        i = 11;
    }
    if let Some((t, j)) = time_at(b, i) {
        time = Some(t);
        i = j;
        if b.get(i) != Some(&b' ') {
            return None;
        }
        i += 1;
    } else if i > 0 {
        return None;
    }
    // Metadata `k=v ` pairs, then `[level]`.
    let meta_start = i;
    loop {
        match b.get(i)? {
            b'[' => break,
            _ if time.is_none() => return None,
            _ => {
                // One `key=value` word.
                let start = i;
                while i < b.len() && b[i] != b' ' {
                    i += 1;
                }
                if !b[start..i].contains(&b'=') || i >= b.len() {
                    return None;
                }
                i += 1;
            }
        }
    }
    let meta_end = i.saturating_sub(1).max(meta_start);
    let close = line[i..].find(']')? + i;
    let level = Level::parse(&line[i + 1..close])?;
    let mut msg = close + 1;
    if b.get(msg) == Some(&b' ') {
        msg += 1;
    }
    Some(Header {
        time,
        meta: (meta_start, meta_end),
        level,
        msg,
    })
}

/// Leading spaces.
pub fn indent(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

/// A line of only spaces.
pub fn is_blank(line: &str) -> bool {
    line.bytes().all(|c| c == b' ')
}

/// `Compiling 3 files (.ex)`.
pub fn is_compiling(line: &str) -> bool {
    line.strip_prefix("Compiling ")
        .and_then(|r| r.split_once(' '))
        .is_some_and(|(n, rest)| {
            n.bytes().all(|c| c.is_ascii_digit())
                && (rest.starts_with("file") || rest.starts_with("files"))
        })
}

/// `== Compilation error in file lib/x.ex ==`: the file.
pub fn compilation_error_file(line: &str) -> Option<&str> {
    line.strip_prefix("== Compilation error in file ")?
        .strip_suffix(" ==")
}

/// A compiler diagnostic's first line: `    warning: …` / `    error: …` (or at column 0).
/// Returns (is_error, message start).
pub fn diagnostic(line: &str) -> Option<(bool, usize)> {
    let ind = indent(line);
    if ind > 8 {
        return None;
    }
    let r = &line[ind..];
    if let Some(m) = r.strip_prefix("warning: ") {
        return Some((false, line.len() - m.len()));
    }
    if let Some(m) = r.strip_prefix("error: ") {
        return Some((true, line.len() - m.len()));
    }
    None
}

/// A line of a box-drawn snippet (`    │`, `  5 │ code`, `    └─ lib/x.ex:5:13: …`, ` ...`).
pub fn is_box(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with('│') || t.starts_with("└─") || t == "..." || {
        let digits = t.bytes().take_while(u8::is_ascii_digit).count();
        digits > 0 && t[digits..].trim_start().starts_with('│')
    }
}

/// `    └─ lib/x.ex:5:13: Mod.fun/1` (or `└─ (shop 0.1.0) lib/x.ex:5:5: …`): the location.
pub fn box_location(line: &str) -> Option<(String, u32, Option<u32>)> {
    let t = line.trim_start().strip_prefix("└─ ")?;
    let t = if t.starts_with('(') {
        t.split_once(") ").map_or(t, |(_, r)| r)
    } else {
        t
    };
    location(t)
}

/// `lib/x.ex:5:13` or `lib/x.ex:5` at the start of `t`.
pub fn location(t: &str) -> Option<(String, u32, Option<u32>)> {
    let end = t.find(": ").unwrap_or(t.len());
    let loc = t[..end].trim_end_matches(':');
    let mut parts = loc.rsplitn(3, ':');
    let a = parts.next()?;
    let b = parts.next()?;
    match parts.next() {
        Some(file) if b.parse::<u32>().is_ok() && a.parse::<u32>().is_ok() => {
            Some((file.to_owned(), b.parse().ok()?, a.parse().ok()))
        }
        _ => {
            let file = loc.rsplit_once(':')?.0;
            (!file.is_empty() && file.contains('.')).then_some(())?;
            Some((file.to_owned(), a.parse().ok()?, None))
        }
    }
}

/// An ExUnit failure's first line: `  1) test name (Mod)`.
pub fn is_test_failure(line: &str) -> bool {
    let t = line.trim_start();
    let ind = indent(line);
    let digits = t.bytes().take_while(u8::is_ascii_digit).count();
    (1..=4).contains(&ind)
        && digits > 0
        && (t[digits..].starts_with(") test ")
            || t[digits..].starts_with(") doctest ")
            || t[digits..].starts_with(") property "))
}

/// Lines that start output of their own and never continue a Logger message.
pub fn is_strong_start(line: &str) -> bool {
    is_compiling(line)
        || compilation_error_file(line).is_some()
        || line.starts_with("Generated ") && line.ends_with(" app")
        || line.starts_with("Running ExUnit with seed")
        || line.starts_with("Finished in ")
        || line.starts_with("==> ")
        || line.starts_with("Interactive Elixir (")
        || line.starts_with("Erlang/OTP ")
        || line.starts_with("iex(")
        || is_test_failure(line)
        || diagnostic(line).is_some_and(|_| indent(line) == 4 || indent(line) == 0)
}

/// `** (Module) message` (at any indentation): the module and the message start.
pub fn exception(line: &str) -> Option<(&str, usize)> {
    let t = line.trim_start();
    let r = t.strip_prefix("** (")?;
    let close = r.find(')')?;
    let module = &r[..close];
    let msg_start = line.len() - r.len() + close + 1;
    let msg_start = if line.as_bytes().get(msg_start) == Some(&b' ') {
        msg_start + 1
    } else {
        msg_start
    };
    Some((module, msg_start))
}

/// The HTTP verbs Phoenix logs.
const VERBS: &[&str] = &["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];

/// `GET /path`: (verb, path).
pub fn request_line(msg: &str) -> Option<(&str, &str)> {
    let (verb, path) = msg.split_once(' ')?;
    (VERBS.contains(&verb) && path.starts_with('/') && !path.contains(' ')).then_some((verb, path))
}

/// `Sent 200 in 3ms` / `Chunked 200 in 3ms`: (status, duration).
pub fn response_line(msg: &str) -> Option<(u16, &str)> {
    let r = msg
        .strip_prefix("Sent ")
        .or_else(|| msg.strip_prefix("Chunked "))?;
    let (status, rest) = r.split_once(' ')?;
    let dur = rest.strip_prefix("in ")?;
    Some((status.parse().ok()?, dur))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headers() {
        let l = "05:41:40.208 request_id=GPPLkRIgJ-xqUnkAABzG [error] ** (FunctionClauseError) no";
        let h = header(l).unwrap();
        assert_eq!(h.level, Level::Error);
        assert_eq!(h.request_id(l), Some("GPPLkRIgJ-xqUnkAABzG"));
        assert_eq!(&l[h.msg..], "** (FunctionClauseError) no");
        assert_eq!(h.time, Some(((5 * 60 + 41) * 60 + 40) * 1000 + 208));
        let g = header("05:41:45.287 [error] GenServer Shop.Cart terminating").unwrap();
        assert_eq!(
            g.request_id("05:41:45.287 [error] GenServer Shop.Cart terminating"),
            None
        );
        assert!(header("[info] hello").is_some());
        assert!(header("2026-12-23 05:41:45.287 [warning] x").is_some());
        assert!(header("Last message: {:x}").is_none());
        assert!(header("  [info] x").is_none());
        assert!(header("05:41:45.287 hello [info] x").is_none());
    }

    #[test]
    fn shapes() {
        assert!(is_compiling("Compiling 1 file (.ex)"));
        assert!(is_compiling("Compiling 23 files (.ex)"));
        assert_eq!(
            diagnostic("    warning: unused alias Catalog").map(|d| d.0),
            Some(false)
        );
        assert!(is_box("    │"));
        assert!(is_box(" 43 │       Phoenix.PubSub.broadcast"));
        assert_eq!(
            box_location("    └─ lib/shop/catalog.ex:43:45: Shop.Catalog.create_product/1"),
            Some(("lib/shop/catalog.ex".into(), 43, Some(45)))
        );
        assert_eq!(
            box_location("    └─ (shop 0.1.0) lib/shop/greeting.ex:5:5: Shop.Greeting.hello/1"),
            Some(("lib/shop/greeting.ex".into(), 5, Some(5)))
        );
        assert_eq!(
            box_location("    └─ lib/shop_web/controllers/report_controller.ex:4:3"),
            Some((
                "lib/shop_web/controllers/report_controller.ex".into(),
                4,
                Some(3)
            ))
        );
        assert!(is_test_failure(
            "  1) test order total adds up the lines (Shop.O01FailureTest)"
        ));
        assert_eq!(
            request_line("GET /api/products"),
            Some(("GET", "/api/products"))
        );
        assert_eq!(response_line("Sent 500 in 18ms"), Some((500, "18ms")));
        assert_eq!(
            exception("** (RuntimeError) boom").map(|e| e.0),
            Some("RuntimeError")
        );
    }
}
