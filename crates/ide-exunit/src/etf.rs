//! A bounded decoder for the subset of the Erlang external term format (ETF) the ExUnit
//! formatter sends (ADR 0090): integers, floats, atoms, binaries, lists, tuples and maps.
//!
//! Decoding borrows from the input: atoms and binaries are `&[u8]` slices, so a decoded
//! event costs one small `Vec` per list, tuple or map and nothing per string. Pids, ports,
//! references, funs and compressed terms are rejected; the formatter never sends them.
//!
//! Invariants: never panics on any input; depth is limited to [`MAX_DEPTH`]; every length
//! is checked against the remaining input before anything is allocated, so a hostile
//! length cannot cause a large allocation.

use std::fmt;

/// Deepest nesting accepted (the formatter's events nest at most 5 levels).
pub const MAX_DEPTH: usize = 32;

const VERSION: u8 = 131;
const NEW_FLOAT: u8 = 70;
const SMALL_INTEGER: u8 = 97;
const INTEGER: u8 = 98;
const ATOM: u8 = 100;
const SMALL_TUPLE: u8 = 104;
const LARGE_TUPLE: u8 = 105;
const NIL: u8 = 106;
const STRING: u8 = 107;
const LIST: u8 = 108;
const BINARY: u8 = 109;
const SMALL_BIG: u8 = 110;
const SMALL_ATOM: u8 = 115;
const MAP: u8 = 116;
const ATOM_UTF8: u8 = 118;
const SMALL_ATOM_UTF8: u8 = 119;

/// A decoded term, borrowing atoms and binaries from the input.
#[derive(Clone, Debug, PartialEq)]
pub enum Term<'a> {
    /// An integer that fits in `i64` (larger bignums are an error).
    Int(i64),
    /// A float.
    Float(f64),
    /// An atom's UTF-8 (or Latin-1, for the legacy tags) name.
    Atom(&'a [u8]),
    /// A binary.
    Binary(&'a [u8]),
    /// A proper list (`STRING_EXT` lists of bytes become `Bytes`).
    List(Vec<Term<'a>>),
    /// A list of small integers sent as `STRING_EXT` (an Erlang charlist).
    Bytes(&'a [u8]),
    /// A tuple.
    Tuple(Vec<Term<'a>>),
    /// A map, in encoding order.
    Map(Vec<(Term<'a>, Term<'a>)>),
}

/// Why a payload could not be decoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EtfError {
    /// The first byte is not 131.
    BadVersion,
    /// The input ended inside a term.
    Truncated,
    /// A tag this decoder does not accept.
    UnsupportedTag(u8),
    /// An integer does not fit in `i64`.
    IntegerTooLarge,
    /// An improper list (tail other than `[]`).
    ImproperList,
    /// Nesting beyond [`MAX_DEPTH`].
    TooDeep,
    /// Bytes left over after the term.
    TrailingBytes,
}

impl fmt::Display for EtfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadVersion => f.write_str("not an external term (version byte)"),
            Self::Truncated => f.write_str("term truncated"),
            Self::UnsupportedTag(t) => write!(f, "unsupported term tag {t}"),
            Self::IntegerTooLarge => f.write_str("integer too large"),
            Self::ImproperList => f.write_str("improper list"),
            Self::TooDeep => f.write_str("term nested too deeply"),
            Self::TrailingBytes => f.write_str("trailing bytes after term"),
        }
    }
}

impl std::error::Error for EtfError {}

/// Decodes one complete term (`term_to_binary/1` output) from `input`.
pub fn decode(input: &[u8]) -> Result<Term<'_>, EtfError> {
    let (&v, rest) = input.split_first().ok_or(EtfError::Truncated)?;
    if v != VERSION {
        return Err(EtfError::BadVersion);
    }
    let mut d = Decoder { buf: rest, pos: 0 };
    let t = d.term(0)?;
    if d.pos != d.buf.len() {
        return Err(EtfError::TrailingBytes);
    }
    Ok(t)
}

struct Decoder<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Decoder<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], EtfError> {
        let end = self.pos.checked_add(n).ok_or(EtfError::Truncated)?;
        let s = self.buf.get(self.pos..end).ok_or(EtfError::Truncated)?;
        self.pos = end;
        Ok(s)
    }

    fn u8(&mut self) -> Result<u8, EtfError> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<usize, EtfError> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]) as usize)
    }

    fn u32(&mut self) -> Result<usize, EtfError> {
        let b = self.take(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize)
    }

    fn remaining(&self) -> usize {
        self.buf.len() - self.pos
    }

    /// A container of `n` elements needs at least one byte each: refuse counts the input
    /// cannot hold before allocating.
    fn check_count(&self, n: usize) -> Result<(), EtfError> {
        if n > self.remaining() {
            Err(EtfError::Truncated)
        } else {
            Ok(())
        }
    }

    fn term(&mut self, depth: usize) -> Result<Term<'a>, EtfError> {
        if depth > MAX_DEPTH {
            return Err(EtfError::TooDeep);
        }
        let tag = self.u8()?;
        match tag {
            SMALL_INTEGER => Ok(Term::Int(i64::from(self.u8()?))),
            INTEGER => {
                let b = self.take(4)?;
                Ok(Term::Int(i64::from(i32::from_be_bytes([
                    b[0], b[1], b[2], b[3],
                ]))))
            }
            SMALL_BIG => {
                let n = self.u8()? as usize;
                let sign = self.u8()?;
                let digits = self.take(n)?;
                if n > 8 {
                    return Err(EtfError::IntegerTooLarge);
                }
                let mut mag: u64 = 0;
                for (i, d) in digits.iter().enumerate() {
                    mag |= u64::from(*d) << (8 * i);
                }
                if sign == 0 {
                    i64::try_from(mag)
                        .map(Term::Int)
                        .map_err(|_| EtfError::IntegerTooLarge)
                } else if mag <= i64::MAX as u64 + 1 {
                    Ok(Term::Int((mag as i64).wrapping_neg()))
                } else {
                    Err(EtfError::IntegerTooLarge)
                }
            }
            NEW_FLOAT => {
                let b = self.take(8)?;
                let mut a = [0u8; 8];
                a.copy_from_slice(b);
                Ok(Term::Float(f64::from_be_bytes(a)))
            }
            ATOM_UTF8 | ATOM => {
                let n = self.u16()?;
                Ok(Term::Atom(self.take(n)?))
            }
            SMALL_ATOM_UTF8 | SMALL_ATOM => {
                let n = self.u8()? as usize;
                Ok(Term::Atom(self.take(n)?))
            }
            BINARY => {
                let n = self.u32()?;
                Ok(Term::Binary(self.take(n)?))
            }
            NIL => Ok(Term::List(Vec::new())),
            STRING => {
                let n = self.u16()?;
                Ok(Term::Bytes(self.take(n)?))
            }
            LIST => {
                let n = self.u32()?;
                self.check_count(n)?;
                let mut items = Vec::with_capacity(n);
                for _ in 0..n {
                    items.push(self.term(depth + 1)?);
                }
                if self.u8()? != NIL {
                    return Err(EtfError::ImproperList);
                }
                Ok(Term::List(items))
            }
            SMALL_TUPLE => {
                let n = self.u8()? as usize;
                self.tuple(n, depth)
            }
            LARGE_TUPLE => {
                let n = self.u32()?;
                self.tuple(n, depth)
            }
            MAP => {
                let n = self.u32()?;
                self.check_count(n.saturating_mul(2))?;
                let mut pairs = Vec::with_capacity(n);
                for _ in 0..n {
                    let k = self.term(depth + 1)?;
                    let v = self.term(depth + 1)?;
                    pairs.push((k, v));
                }
                Ok(Term::Map(pairs))
            }
            other => Err(EtfError::UnsupportedTag(other)),
        }
    }

    fn tuple(&mut self, n: usize, depth: usize) -> Result<Term<'a>, EtfError> {
        self.check_count(n)?;
        let mut items = Vec::with_capacity(n);
        for _ in 0..n {
            items.push(self.term(depth + 1)?);
        }
        Ok(Term::Tuple(items))
    }
}

impl<'a> Term<'a> {
    /// The value under atom key `key`, if this is a map that has it.
    pub fn get(&self, key: &str) -> Option<&Term<'a>> {
        match self {
            Term::Map(pairs) => pairs.iter().find_map(|(k, v)| match k {
                Term::Atom(a) if *a == key.as_bytes() => Some(v),
                _ => None,
            }),
            _ => None,
        }
    }

    /// True for the atom `nil` (Elixir's `nil`) and for a missing value.
    pub fn is_nil(&self) -> bool {
        matches!(self, Term::Atom(b"nil"))
    }

    /// The atom's name, if this is an atom.
    pub fn atom(&self) -> Option<&'a str> {
        match self {
            Term::Atom(a) => std::str::from_utf8(a).ok(),
            _ => None,
        }
    }

    /// The integer, if this is one.
    pub fn int(&self) -> Option<i64> {
        match self {
            Term::Int(i) => Some(*i),
            _ => None,
        }
    }

    /// `true`/`false` atoms.
    pub fn bool(&self) -> Option<bool> {
        match self {
            Term::Atom(b"true") => Some(true),
            Term::Atom(b"false") => Some(false),
            _ => None,
        }
    }

    /// A binary (or charlist) as text; invalid UTF-8 is replaced (U+FFFD). `nil` and other
    /// terms give `None`.
    pub fn text(&self) -> Option<String> {
        match self {
            Term::Binary(b) | Term::Bytes(b) => Some(String::from_utf8_lossy(b).into_owned()),
            _ => None,
        }
    }

    /// The elements, if this is a list (an empty charlist counts as an empty list).
    pub fn list(&self) -> Option<&[Term<'a>]> {
        match self {
            Term::List(items) => Some(items),
            Term::Bytes([]) => Some(&[]),
            _ => None,
        }
    }

    /// The elements, if this is a tuple.
    pub fn tuple(&self) -> Option<&[Term<'a>]> {
        match self {
            Term::Tuple(items) => Some(items),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_the_formatters_shapes() {
        // :erlang.term_to_binary(%{a: 1, b: "x", c: [nil, true], d: {1, -300}, e: 1.5})
        let bytes: &[u8] = &[
            131, 116, 0, 0, 0, 5, 119, 1, 99, 108, 0, 0, 0, 2, 119, 3, 110, 105, 108, 119, 4, 116,
            114, 117, 101, 106, 119, 1, 97, 97, 1, 119, 1, 98, 109, 0, 0, 0, 1, 120, 119, 1, 100,
            104, 2, 97, 1, 98, 255, 255, 254, 212, 119, 1, 101, 70, 63, 248, 0, 0, 0, 0, 0, 0,
        ];
        let t = decode(bytes).unwrap();
        assert_eq!(t.get("a").and_then(Term::int), Some(1));
        assert_eq!(t.get("b").and_then(Term::text).as_deref(), Some("x"));
        let c = t.get("c").and_then(Term::list).unwrap();
        assert!(c[0].is_nil());
        assert_eq!(c[1].bool(), Some(true));
        let d = t.get("d").and_then(Term::tuple).unwrap();
        assert_eq!((d[0].int(), d[1].int()), (Some(1), Some(-300)));
        assert_eq!(t.get("e"), Some(&Term::Float(1.5)));
        assert!(t.get("zzz").is_none());
    }

    #[test]
    fn big_integers() {
        // 2^40 = term_to_binary(1099511627776): SMALL_BIG, 6 digits.
        let b = [131, 110, 6, 0, 0, 0, 0, 0, 0, 1];
        assert_eq!(decode(&b).unwrap(), Term::Int(1 << 40));
        let neg = [131, 110, 6, 1, 0, 0, 0, 0, 0, 1];
        assert_eq!(decode(&neg).unwrap(), Term::Int(-(1 << 40)));
        let huge = [131, 110, 9, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
        assert_eq!(decode(&huge), Err(EtfError::IntegerTooLarge));
        let min = [131, 110, 8, 1, 0, 0, 0, 0, 0, 0, 0, 0x80];
        assert_eq!(decode(&min).unwrap(), Term::Int(i64::MIN));
    }

    #[test]
    fn rejects_garbage_without_panicking() {
        assert_eq!(decode(&[]), Err(EtfError::Truncated));
        assert_eq!(decode(&[1, 2]), Err(EtfError::BadVersion));
        // A list claiming 4 billion elements in a 10-byte input: no allocation, an error.
        assert_eq!(
            decode(&[131, 108, 255, 255, 255, 255, 106]),
            Err(EtfError::Truncated)
        );
        assert_eq!(
            decode(&[131, 116, 255, 255, 255, 255]),
            Err(EtfError::Truncated)
        );
        assert_eq!(decode(&[131, 103]), Err(EtfError::UnsupportedTag(103)));
        assert_eq!(decode(&[131, 106, 0]), Err(EtfError::TrailingBytes));
        // Improper list [1 | 2].
        assert_eq!(
            decode(&[131, 108, 0, 0, 0, 1, 97, 1, 97, 2]),
            Err(EtfError::ImproperList)
        );
        // Deep nesting.
        let mut deep = vec![131];
        for _ in 0..40 {
            deep.extend_from_slice(&[108, 0, 0, 0, 1]);
        }
        deep.extend(std::iter::repeat_n(106, 41));
        assert_eq!(decode(&deep), Err(EtfError::TooDeep));
        // Every prefix of a valid term fails cleanly.
        let ok = [131, 116, 0, 0, 0, 1, 119, 1, 97, 109, 0, 0, 0, 2, 104, 105];
        assert!(decode(&ok).is_ok());
        for n in 0..ok.len() {
            assert!(decode(&ok[..n]).is_err());
        }
    }
}
