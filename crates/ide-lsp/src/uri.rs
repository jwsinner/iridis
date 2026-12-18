//! `file:` URIs for paths, encoded exactly the way Expert (and vscode-uri) encode them, so a
//! URI the IDE sends and a URI Expert computes for the same file are byte-identical.
//!
//! - Every byte except ASCII unreserved characters (`A-Z a-z 0-9 - . _ ~`) and `/` is
//!   percent-encoded.
//! - Windows: `C:\a b\x.ex` becomes `file:///c%3A/a%20b/x.ex` (drive letter lowercased, as
//!   Expert's `Forge.Document.Path` does when it reads one back); UNC `\\host\share\x` becomes
//!   `file://host/share/x`.
//!
//! Decoding accepts both encoded and literal drive colons and either drive-letter case.

use std::path::{Path, PathBuf};

/// The `file:` URI of an absolute `path`.
pub fn path_to_uri(path: &Path) -> String {
    let s = path.to_string_lossy();
    let mut out = String::with_capacity(s.len() + 16);
    out.push_str("file://");
    if cfg!(windows) {
        let s = s.replace('\\', "/");
        if let Some(rest) = s.strip_prefix("//") {
            // UNC: authority is the host.
            let (host, p) = rest.split_once('/').unwrap_or((rest, ""));
            encode_into(&mut out, host);
            out.push('/');
            encode_into(&mut out, p);
        } else {
            let b = s.as_bytes();
            if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
                out.push('/');
                out.push(b[0].to_ascii_lowercase() as char);
                out.push_str("%3A");
                encode_into(&mut out, &s[2..]);
            } else {
                if !s.starts_with('/') {
                    out.push('/');
                }
                encode_into(&mut out, &s);
            }
        }
    } else {
        if !s.starts_with('/') {
            out.push('/');
        }
        encode_into(&mut out, &s);
    }
    out
}

/// The path of a `file:` URI, or `None` for other schemes or invalid encodings.
pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = strip_prefix_ignore_case(uri, "file://")?;
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let path = decode(path)?;
    let authority = decode(authority)?;
    if cfg!(windows) {
        let mut p = if !authority.is_empty() && !authority.eq_ignore_ascii_case("localhost") {
            if authority.len() == 2 && authority.as_bytes()[1] == b':' {
                format!("{authority}{path}")
            } else {
                format!("//{authority}{path}")
            }
        } else {
            let b = path.as_bytes();
            if b.len() >= 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':' {
                path[1..].to_owned()
            } else {
                path
            }
        };
        // Canonical form for comparisons: uppercase drive letter, backslashes.
        if p.as_bytes().get(1) == Some(&b':') {
            p[..1].make_ascii_uppercase();
        }
        Some(PathBuf::from(p.replace('/', "\\")))
    } else if authority.is_empty() || authority.eq_ignore_ascii_case("localhost") {
        Some(PathBuf::from(path))
    } else {
        Some(PathBuf::from(format!("//{authority}{path}")))
    }
}

/// `path` in the form [`uri_to_path`] returns, so paths from the caller and paths decoded
/// from server URIs compare equal (on Windows: uppercase drive letter, backslashes).
pub fn normalize(path: &Path) -> PathBuf {
    if cfg!(windows) {
        let mut s = path.to_string_lossy().replace('/', "\\");
        if s.as_bytes().get(1) == Some(&b':') {
            s[..1].make_ascii_uppercase();
        }
        PathBuf::from(s)
    } else {
        path.to_path_buf()
    }
}

fn strip_prefix_ignore_case<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() >= prefix.len()
        && s.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
    {
        Some(&s[prefix.len()..])
    } else {
        None
    }
}

fn encode_into(out: &mut String, s: &str) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'/') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 15) as usize] as char);
        }
    }
}

fn decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = |c: u8| (c as char).to_digit(16);
            let hi = hex(*b.get(i + 1)?)?;
            let lo = hex(*b.get(i + 2)?)?;
            out.push((hi * 16 + lo) as u8);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn unix_round_trip() {
        let p = Path::new("/tmp/a b/é#x?.ex");
        let u = path_to_uri(p);
        assert_eq!(u, "file:///tmp/a%20b/%C3%A9%23x%3F.ex");
        assert_eq!(uri_to_path(&u).unwrap(), p);
        assert_eq!(
            uri_to_path("file://localhost/x/y").unwrap(),
            Path::new("/x/y")
        );
        assert_eq!(uri_to_path("untitled:Untitled-1"), None);
        assert_eq!(uri_to_path("file:///bad%zz"), None);
    }

    #[cfg(windows)]
    #[test]
    fn windows_round_trip() {
        let p = Path::new(r"C:\Users\me\a b\x.ex");
        let u = path_to_uri(p);
        assert_eq!(u, "file:///c%3A/Users/me/a%20b/x.ex");
        assert_eq!(uri_to_path(&u).unwrap(), p);
        assert_eq!(uri_to_path("file:///C:/Users/me/a%20b/x.ex").unwrap(), p);
        assert_eq!(uri_to_path("file:///c%3a/Users/me/a%20b/x.ex").unwrap(), p);
        let unc = Path::new(r"\\host\share\x.ex");
        assert_eq!(path_to_uri(unc), "file://host/share/x.ex");
        assert_eq!(uri_to_path("file://host/share/x.ex").unwrap(), unc);
        assert_eq!(normalize(Path::new("c:/a/b")), Path::new(r"C:\a\b"));
    }

    #[test]
    fn parses_as_lsp_uri() {
        let p = std::env::temp_dir().join("x y.ex");
        let u = path_to_uri(&p);
        let parsed: lsp_types::Uri = u.parse().unwrap();
        assert_eq!(parsed.as_str(), u);
    }
}
