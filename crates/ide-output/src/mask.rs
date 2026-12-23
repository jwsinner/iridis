//! Secrets masked in what a card, a tree or a copy shows (spec §8.8.2, G12; DBG-07's rules,
//! ADR 0103): values of secret-named fields and the password of a URL.
//!
//! The field-name words and the normalisation are the helper's (`iridis_helper_term`):
//! the name lowercased with `_`, `-`, `.` and spaces removed, then searched for any of the
//! words, so `api_key`, `apiKey` and `API-KEY` all match "apikey". Best-effort, by name
//! only, like the helper. The raw text is never changed; only the readable copies are.

use std::borrow::Cow;

/// Field-name fragments of secrets (the helper's `secret_words/0`).
pub const SECRET_WORDS: &[&str] = &[
    "password",
    "passwd",
    "passphrase",
    "pwd",
    "secret",
    "token",
    "apikey",
    "privatekey",
    "privkey",
    "accesskey",
    "authkey",
    "signingkey",
    "encryptionkey",
    "credential",
    "cookie",
    "authorization",
    "bearer",
    "salt",
];

/// What a masked value shows (the term view's text for a masked node).
pub const MASK: &str = "**masked**";

/// Whether a field named `name` holds a secret.
pub fn is_secret_name(name: &str) -> bool {
    if name.len() > 64 {
        return false;
    }
    let mut norm = String::with_capacity(name.len());
    for c in name.chars() {
        match c {
            '_' | '-' | '.' | ' ' => {}
            c => norm.extend(c.to_lowercase()),
        }
    }
    SECRET_WORDS.iter().any(|w| norm.contains(w))
}

/// `text` with the values of secret-named fields (`password: "…"`, `"api_key" => "…"`,
/// `token=…`) and URL passwords (`scheme://user:pw@host`) replaced by [`MASK`] /
/// `*****`. Borrowed when nothing matched.
pub fn mask_text(text: &str) -> Cow<'_, str> {
    let b = text.as_bytes();
    let mut out: Option<String> = None;
    let mut copied = 0;
    let mut i = 0;
    while i < b.len() {
        // A key ends here: `name: `, `"name" => `, `name=`.
        if let Some((name, value_start)) = key_at(text, i)
            && is_secret_name(name)
        {
            let end = value_end(b, value_start);
            if end > value_start
                && &text[value_start..end] != MASK
                && &text[value_start..end] != "\"[FILTERED]\""
            {
                let o = out.get_or_insert_with(|| String::with_capacity(text.len()));
                o.push_str(&text[copied..value_start]);
                o.push_str(MASK);
                copied = end;
                i = end;
                continue;
            }
        }
        // A URL with a password.
        if b[i] == b':' && b[i..].starts_with(b"://") {
            if let Some((pw_start, pw_end)) = url_password(b, i + 3)
                && pw_start >= copied
            {
                let o = out.get_or_insert_with(|| String::with_capacity(text.len()));
                o.push_str(&text[copied..pw_start]);
                o.push_str("*****");
                copied = pw_end;
                i = pw_end;
                continue;
            }
            i += 3;
            continue;
        }
        i += 1;
    }
    match out {
        None => Cow::Borrowed(text),
        Some(mut o) => {
            o.push_str(&text[copied..]);
            Cow::Owned(o)
        }
    }
}

/// An N-01 explanation with the values it quotes masked (a `MatchError`'s "Here it was
/// `…`" quotes the value; ADR 1000).
pub fn mask_explanation(mut e: ide_mix::explain::Explanation) -> ide_mix::explain::Explanation {
    if let Cow::Owned(t) = mask_text(&e.title) {
        e.title = t;
    }
    if let Cow::Owned(b) = mask_text(&e.body) {
        e.body = b;
    }
    e
}

/// A field name ending at a key separator that starts at `i`: `name: v` (an atom key),
/// `"name" => v`, `name=v`. Returns the name and where the value starts.
fn key_at(text: &str, i: usize) -> Option<(&str, usize)> {
    let b = text.as_bytes();
    let name_char = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b'-';
    match b[i] {
        b':' if b.get(i + 1) == Some(&b' ') => {
            let mut s = i;
            while s > 0 && (name_char(b[s - 1]) || b[s - 1] == b'?' || b[s - 1] == b'!') {
                s -= 1;
            }
            // Not `Mod.fun:`; not a `::` type.
            (s < i && (s == 0 || !matches!(b[s - 1], b'.' | b':'))).then(|| (&text[s..i], i + 2))
        }
        b'=' if b.get(i + 1) == Some(&b'>') && i >= 2 && b[i - 1] == b' ' && b[i - 2] == b'"' => {
            let close = i - 2;
            let open = text[..close].rfind('"')?;
            let v = if b.get(i + 2) == Some(&b' ') {
                i + 3
            } else {
                i + 2
            };
            Some((&text[open + 1..close], v))
        }
        b'=' if i > 0
            && name_char(b[i - 1])
            && b.get(i + 1).is_some_and(|c| *c != b'=' && *c != b' ') =>
        {
            let mut s = i;
            while s > 0 && name_char(b[s - 1]) {
                s -= 1;
            }
            Some((&text[s..i], i + 1))
        }
        _ => None,
    }
}

/// The end of one value starting at `s`: a string, a balanced collection, or a bare token
/// up to `,` / `}` / `]` / `)` / `>` / whitespace.
fn value_end(b: &[u8], s: usize) -> usize {
    let Some(&c) = b.get(s) else { return s };
    match c {
        b'"' | b'\'' => {
            let mut i = s + 1;
            while i < b.len() {
                match b[i] {
                    b'\\' => i += 2,
                    q if q == c => return i + 1,
                    _ => i += 1,
                }
            }
            b.len()
        }
        b'%' | b'[' | b'{' | b'#' | b'<' | b'~' => {
            let mut depth = 0i32;
            let mut i = s;
            let mut in_str = false;
            while i < b.len() {
                let ch = b[i];
                if in_str {
                    match ch {
                        b'\\' => i += 1,
                        b'"' => in_str = false,
                        _ => {}
                    }
                } else {
                    match ch {
                        b'"' => in_str = true,
                        b'{' | b'[' | b'(' | b'<' => depth += 1,
                        b'}' | b']' | b')' | b'>' => {
                            depth -= 1;
                            if depth <= 0 {
                                return i + 1;
                            }
                        }
                        b',' if depth <= 0 => return i,
                        _ => {}
                    }
                }
                i += 1;
            }
            b.len()
        }
        _ => {
            let mut i = s;
            while i < b.len()
                && !matches!(b[i], b',' | b'}' | b']' | b')' | b'>' | b' ' | b'&' | b'\t')
            {
                i += 1;
            }
            i
        }
    }
}

/// In `user:password@host` after `://` at `s`: the password's byte range.
fn url_password(b: &[u8], s: usize) -> Option<(usize, usize)> {
    let mut end = s;
    while end < b.len() && !matches!(b[end], b'/' | b'?' | b'#' | b' ' | b'"' | b'\'') {
        end += 1;
    }
    let auth = &b[s..end];
    let at = auth.iter().rposition(|&c| c == b'@')?;
    let colon = auth[..at].iter().position(|&c| c == b':')?;
    (colon + 1 < at).then_some((s + colon + 1, s + at))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert!(is_secret_name("api_key"));
        assert!(is_secret_name("apiKey"));
        assert!(is_secret_name("API-KEY"));
        assert!(is_secret_name("database_password"));
        assert!(!is_secret_name("email"));
    }

    #[test]
    fn values_and_urls() {
        let s = r#"%S{id: 1, password: "p@ss, x", api_token: "abc", owner: %O{name: "A"}, url: "ecto://shop:hunter2@localhost/db"}"#;
        let m = mask_text(s);
        assert_eq!(
            m,
            r#"%S{id: 1, password: **masked**, api_token: **masked**, owner: %O{name: "A"}, url: "ecto://shop:*****@localhost/db"}"#
        );
        let p =
            r#"Parameters: %{"api_key" => "K-1", "password" => "[FILTERED]", "email" => "a@b"}"#;
        assert_eq!(
            mask_text(p),
            r#"Parameters: %{"api_key" => **masked**, "password" => "[FILTERED]", "email" => "a@b"}"#
        );
        assert_eq!(mask_text("token=abc&x=1"), "token=**masked**&x=1");
        assert!(matches!(mask_text("nothing here: 1"), Cow::Borrowed(_)));
        assert_eq!(
            mask_text("state: %{secret: %{a: [1, 2]}, b: 2}"),
            "state: %{secret: **masked**, b: 2}"
        );
    }
}
