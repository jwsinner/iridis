//! On-disk format of one dependency's cached index (ADR 0260).
//!
//! One file per dependency, little-endian, read with a single `read` and checked before
//! anything in it is used:
//!
//! ```text
//! header (64 bytes)
//!   0  magic      b"IRIDXDEP"
//!   8  format     u32   FORMAT
//!  12  kind       u32   1 = locked (Hex lock entry), 2 = stat-validated, 3 = project
//!  16  key        [u8; 16]  xxh3-128 of the key material (also the file name)
//!  32  stat       u128  stat fingerprint of the dependency's files (0 for locked)
//!  48  len        u64   payload length
//!  56  check      u64   xxh3-64 of the payload
//! payload
//!   files u32, names u32, rows u32, path_bytes u32, name_bytes u32
//!   per file: path end u32, bytes u64, error nodes u32       (16 bytes each)
//!   per name: end u32
//!   per row:  module u32, name u32, file u32, line u32, col u32,
//!             kind u8, arity_min u8, arity_max u8, pad u8     (24 bytes each)
//!   path text (UTF-8, `/`-separated, relative to the dependency directory)
//!   name text (UTF-8)
//! ```
//!
//! A file that is short, has the wrong magic, format, kind or key, a checksum mismatch, or
//! any out-of-range offset, ID or enum value is rejected as a whole ([`decode`] returns
//! `None`); the caller deletes it and scans the dependency instead.

use xxhash_rust::xxh3::xxh3_64;

use crate::intern::NameId;
use crate::table::CandidateKind;

/// Format revision; bump on any layout change.
pub(crate) const FORMAT: u32 = 1;
pub(crate) const MAGIC: &[u8; 8] = b"IRIDXDEP";
pub(crate) const HEADER: usize = 64;
const COUNTS: usize = 20;
const FILE_REC: usize = 16;
const ROW_REC: usize = 24;

/// How an entry is validated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum Kind {
    /// Keyed by the `mix.lock` entry: valid while the lock entry and the installed marker
    /// match.
    Locked = 1,
    /// Keyed by directory: valid while the stat fingerprint matches.
    Stat = 2,
    /// The project's own files, each validated by its stat fields (`project.rs`).
    Project = 3,
}

/// A row as stored: names and file are local to the entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Row {
    pub module: u32,
    pub name: u32,
    pub file: u32,
    pub line: u32,
    pub col: u32,
    pub kind: CandidateKind,
    pub arity_min: u8,
    pub arity_max: u8,
}

/// What an entry holds, borrowed from the bytes it was decoded from (paths and names are
/// slices of the file's text sections: zero-copy).
#[derive(Debug)]
pub(crate) struct Entry<'a> {
    pub stat: u128,
    files: &'a [u8],
    name_ends: &'a [u8],
    rows: &'a [u8],
    paths: &'a str,
    names: &'a str,
    nfiles: usize,
    nnames: usize,
    nrows: usize,
}

#[inline]
fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

#[inline]
fn u64_at(b: &[u8], i: usize) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[i..i + 8]);
    u64::from_le_bytes(a)
}

fn kind_from(v: u8) -> Option<CandidateKind> {
    use CandidateKind as K;
    Some(match v {
        0 => K::Module,
        1 => K::Protocol,
        2 => K::Impl,
        3 => K::Function,
        4 => K::PrivateFunction,
        5 => K::Macro,
        6 => K::PrivateMacro,
        7 => K::Delegate,
        8 => K::Type,
        9 => K::Callback,
        10 => K::Describe,
        11 => K::Test,
        _ => return None,
    })
}

impl<'a> Entry<'a> {
    pub fn files(&self) -> usize {
        self.nfiles
    }

    pub fn names(&self) -> usize {
        self.nnames
    }

    pub fn rows(&self) -> usize {
        self.nrows
    }

    /// File `i`: relative path, bytes, error nodes.
    pub fn file(&self, i: usize) -> (&'a str, u64, u32) {
        let r = i * FILE_REC;
        let end = u32_at(self.files, r) as usize;
        let start = if i == 0 {
            0
        } else {
            u32_at(self.files, r - FILE_REC) as usize
        };
        (
            &self.paths[start..end],
            u64_at(self.files, r + 4),
            u32_at(self.files, r + 12),
        )
    }

    /// Name `i`.
    pub fn name(&self, i: usize) -> &'a str {
        let end = u32_at(self.name_ends, i * 4) as usize;
        let start = if i == 0 {
            0
        } else {
            u32_at(self.name_ends, i * 4 - 4) as usize
        };
        &self.names[start..end]
    }

    /// Row `i` (validated by [`decode`]).
    pub fn row(&self, i: usize) -> Row {
        let b = &self.rows[i * ROW_REC..(i + 1) * ROW_REC];
        Row {
            module: u32_at(b, 0),
            name: u32_at(b, 4),
            file: u32_at(b, 8),
            line: u32_at(b, 12),
            col: u32_at(b, 16),
            kind: kind_from(b[20]).unwrap_or(CandidateKind::Module),
            arity_min: b[21],
            arity_max: b[22],
        }
    }
}

/// Header fields needed before decoding (file count for walk-order IDs).
pub(crate) fn header_ok(bytes: &[u8], kind: Kind, key: u128) -> bool {
    bytes.len() >= HEADER + COUNTS
        && &bytes[..8] == MAGIC
        && u32_at(bytes, 8) == FORMAT
        && u32_at(bytes, 12) == kind as u32
        && bytes[16..32] == key.to_le_bytes()
        && u64_at(bytes, 48) == (bytes.len() - HEADER) as u64
}

/// Checks and decodes an entry. `None` for anything not exactly as [`encode`] writes it.
pub(crate) fn decode(bytes: &[u8], kind: Kind, key: u128) -> Option<Entry<'_>> {
    if !header_ok(bytes, kind, key) {
        return None;
    }
    let p = &bytes[HEADER..];
    if xxh3_64(p) != u64_at(bytes, 56) {
        return None;
    }
    let e = layout(bytes)?;
    validate(&e).then_some(e)
}

/// Re-reads an entry [`decode`] already accepted (the worker side of a cached
/// dependency): section layout only, no checksum or per-item checks. Still memory-safe on
/// any input (every access is bounds-checked); `None` if the layout does not fit.
pub(crate) fn view(bytes: &[u8]) -> Option<Entry<'_>> {
    if bytes.len() < HEADER + COUNTS {
        return None;
    }
    layout(bytes)
}

fn layout(bytes: &[u8]) -> Option<Entry<'_>> {
    let p = &bytes[HEADER..];
    let mut s = [0u8; 16];
    s.copy_from_slice(&bytes[32..48]);
    let stat = u128::from_le_bytes(s);
    let nfiles = u32_at(p, 0) as usize;
    let nnames = u32_at(p, 4) as usize;
    let nrows = u32_at(p, 8) as usize;
    let path_bytes = u32_at(p, 12) as usize;
    let name_bytes = u32_at(p, 16) as usize;
    let files_at = COUNTS;
    let ends_at = files_at.checked_add(nfiles.checked_mul(FILE_REC)?)?;
    let rows_at = ends_at.checked_add(nnames.checked_mul(4)?)?;
    let paths_at = rows_at.checked_add(nrows.checked_mul(ROW_REC)?)?;
    let names_at = paths_at.checked_add(path_bytes)?;
    if names_at.checked_add(name_bytes)? != p.len() {
        return None;
    }
    let paths = std::str::from_utf8(&p[paths_at..names_at]).ok()?;
    let names = std::str::from_utf8(&p[names_at..]).ok()?;
    Some(Entry {
        stat,
        files: &p[files_at..ends_at],
        name_ends: &p[ends_at..rows_at],
        rows: &p[rows_at..paths_at],
        paths,
        names,
        nfiles,
        nnames,
        nrows,
    })
}

fn validate(e: &Entry<'_>) -> bool {
    let (paths, names) = (e.paths, e.names);
    let (nfiles, nnames, nrows) = (e.nfiles, e.nnames, e.nrows);
    // Offsets nondecreasing, in range and on character boundaries.
    let mut prev = 0usize;
    for i in 0..nfiles {
        let end = u32_at(e.files, i * FILE_REC) as usize;
        if end < prev || end > paths.len() || !paths.is_char_boundary(end) {
            return false;
        }
        prev = end;
    }
    prev = 0;
    for i in 0..nnames {
        let end = u32_at(e.name_ends, i * 4) as usize;
        if end < prev || end > names.len() || !names.is_char_boundary(end) {
            return false;
        }
        prev = end;
    }
    let none = NameId::NONE.0;
    for i in 0..nrows {
        let b = &e.rows[i * ROW_REC..(i + 1) * ROW_REC];
        let m = u32_at(b, 0);
        let n = u32_at(b, 4);
        if (m != none && m as usize >= nnames)
            || (n != none && n as usize >= nnames)
            || u32_at(b, 8) as usize >= nfiles
            || kind_from(b[20]).is_none()
            || b[23] != 0
        {
            return false;
        }
    }
    true
}

/// Builds an entry file. `files` are `(relative path, bytes, error nodes)`; rows refer to
/// `names` and `files` by index.
pub(crate) fn encode(
    kind: Kind,
    key: u128,
    stat: u128,
    files: &[(String, u64, u32)],
    names: &[&str],
    rows: &[Row],
) -> Vec<u8> {
    let path_bytes: usize = files.iter().map(|f| f.0.len()).sum();
    let name_bytes: usize = names.iter().map(|n| n.len()).sum();
    let payload = COUNTS
        + files.len() * FILE_REC
        + names.len() * 4
        + rows.len() * ROW_REC
        + path_bytes
        + name_bytes;
    let mut b = Vec::with_capacity(HEADER + payload);
    b.extend_from_slice(MAGIC);
    b.extend_from_slice(&FORMAT.to_le_bytes());
    b.extend_from_slice(&(kind as u32).to_le_bytes());
    b.extend_from_slice(&key.to_le_bytes());
    b.extend_from_slice(&stat.to_le_bytes());
    b.extend_from_slice(&(payload as u64).to_le_bytes());
    b.extend_from_slice(&0u64.to_le_bytes()); // checksum, filled below
    for v in [files.len(), names.len(), rows.len(), path_bytes, name_bytes] {
        b.extend_from_slice(&(v as u32).to_le_bytes());
    }
    // Fixed-size records are assembled in a stack buffer and appended once each.
    let mut end = 0u32;
    for (p, bytes, errs) in files {
        end += p.len() as u32;
        let mut rec = [0u8; FILE_REC];
        rec[0..4].copy_from_slice(&end.to_le_bytes());
        rec[4..12].copy_from_slice(&bytes.to_le_bytes());
        rec[12..16].copy_from_slice(&errs.to_le_bytes());
        b.extend_from_slice(&rec);
    }
    end = 0;
    for n in names {
        end += n.len() as u32;
        b.extend_from_slice(&end.to_le_bytes());
    }
    for r in rows {
        let mut rec = [0u8; ROW_REC];
        for (k, v) in [r.module, r.name, r.file, r.line, r.col]
            .into_iter()
            .enumerate()
        {
            rec[k * 4..k * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        rec[20] = r.kind as u8;
        rec[21] = r.arity_min;
        rec[22] = r.arity_max;
        b.extend_from_slice(&rec);
    }
    for (p, _, _) in files {
        b.extend_from_slice(p.as_bytes());
    }
    for n in names {
        b.extend_from_slice(n.as_bytes());
    }
    debug_assert_eq!(b.len(), HEADER + payload);
    let check = xxh3_64(&b[HEADER..]);
    b[56..64].copy_from_slice(&check.to_le_bytes());
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<u8> {
        let files = vec![
            ("lib/a.ex".to_owned(), 120, 0),
            ("lib/é/b.ex".to_owned(), 7, 2),
        ];
        let names = ["A", "f", "ünï"];
        let rows = [
            Row {
                module: 0,
                name: NameId::NONE.0,
                file: 0,
                line: 0,
                col: 10,
                kind: CandidateKind::Module,
                arity_min: 0,
                arity_max: 0,
            },
            Row {
                module: 0,
                name: 2,
                file: 1,
                line: 3,
                col: 4,
                kind: CandidateKind::Test,
                arity_min: 1,
                arity_max: 3,
            },
        ];
        encode(Kind::Locked, 7, 9, &files, &names, &rows)
    }

    #[test]
    fn round_trip() {
        let b = sample();
        let e = decode(&b, Kind::Locked, 7).expect("valid");
        assert_eq!(e.stat, 9);
        assert_eq!((e.files(), e.names(), e.rows()), (2, 3, 2));
        assert_eq!(e.file(1), ("lib/é/b.ex", 7, 2));
        assert_eq!(e.name(2), "ünï");
        assert_eq!(e.row(1).kind, CandidateKind::Test);
        assert_eq!(e.row(0).name, NameId::NONE.0);
    }

    #[test]
    fn wrong_key_kind_or_any_flipped_byte_is_rejected() {
        let b = sample();
        assert!(decode(&b, Kind::Locked, 8).is_none());
        assert!(decode(&b, Kind::Stat, 7).is_none());
        for i in 0..b.len() {
            if (32..48).contains(&i) {
                continue; // the stat fingerprint is compared by the caller
            }
            let mut c = b.clone();
            c[i] ^= 0x41;
            assert!(decode(&c, Kind::Locked, 7).is_none(), "byte {i}");
        }
        for n in 0..b.len() {
            assert!(
                decode(&b[..n], Kind::Locked, 7).is_none(),
                "truncated to {n}"
            );
        }
    }
}
