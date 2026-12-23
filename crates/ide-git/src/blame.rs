//! Blame through `git blame --porcelain` (C-09b; ADR 0815): who last changed each line,
//! renames followed as git follows them, and lines not committed yet (the buffer goes to
//! git with `--contents -`, so unsaved edits are attributed too).
//!
//! Parsing is linear and allocates per commit, not per line: a line is three `u32`s.
//! `--no-textconv` keeps line numbers those of the text (and runs no textconv program).

use std::ffi::OsStr;

use gix::bstr::{BStr, ByteSlice};

use crate::cli::{Access, Cancel, GitCli, READ_TIMEOUT};
use crate::repo::GitError;

/// One commit that owns lines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlameCommit {
    /// The full object id in hex (40 or 64 characters; all zeros when not committed).
    pub id: String,
    /// The author's name.
    pub author: String,
    /// The author's email, without the angle brackets.
    pub author_mail: String,
    /// Author time, seconds since the Unix epoch.
    pub author_time: i64,
    /// The author's time zone as git writes it (`+0100`).
    pub author_tz: String,
    /// Committer time.
    pub committer_time: i64,
    /// The message's first line.
    pub summary: String,
    /// The repository's first commit or a `--since` limit (git's `boundary`).
    pub boundary: bool,
    /// The commit before it and the path there (`previous`), for "diff of this change".
    pub previous: Option<(String, String)>,
}

impl BlameCommit {
    /// Lines not committed yet (the working copy or the buffer).
    pub fn is_uncommitted(&self) -> bool {
        self.id.bytes().all(|b| b == b'0')
    }

    /// The first 7 characters of the id.
    pub fn short_id(&self) -> &str {
        &self.id[..self.id.len().min(7)]
    }
}

/// One line of the blamed text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlameLine {
    /// Index into [`Blame::commits`].
    pub commit: u32,
    /// Its line number in that commit's version of the file (1-based).
    pub orig_line: u32,
    /// Index into [`Blame::paths`]: the file's path in that commit (renames).
    pub path: u32,
}

/// A blamed file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Blame {
    /// The commits, in the order git first mentioned them.
    pub commits: Vec<BlameCommit>,
    /// One entry per line of the text, in order.
    pub lines: Vec<BlameLine>,
    /// Paths the lines came from.
    pub paths: Vec<String>,
}

impl Blame {
    /// The commit of line `row` (0-based).
    pub fn commit_of(&self, row: usize) -> Option<&BlameCommit> {
        let l = self.lines.get(row)?;
        self.commits.get(l.commit as usize)
    }
}

/// Blames `rel` (repository-relative, `/`-separated). `contents`: the text to blame
/// instead of the file on disk (the editor buffer); its lines past `HEAD` come back as
/// not committed.
pub fn blame(
    cli: &GitCli,
    rel: &BStr,
    contents: Option<&[u8]>,
    cancel: &Cancel,
) -> Result<Blame, GitError> {
    let r = rel.to_str_lossy();
    let mut args = vec![
        OsStr::new("blame"),
        OsStr::new("--porcelain"),
        OsStr::new("--no-textconv"),
    ];
    if contents.is_some() {
        args.push(OsStr::new("--contents"));
        args.push(OsStr::new("-"));
    }
    args.push(OsStr::new("--"));
    args.push(OsStr::new(r.as_ref()));
    let out = cli.run_ok(Access::Read, &args, contents, READ_TIMEOUT, cancel)?;
    parse_porcelain(&out.stdout)
}

fn num(b: &[u8]) -> Option<u32> {
    let mut v: u32 = 0;
    if b.is_empty() {
        return None;
    }
    for &c in b {
        if !c.is_ascii_digit() {
            return None;
        }
        v = v.checked_mul(10)?.checked_add(u32::from(c - b'0'))?;
    }
    Some(v)
}

fn int(b: &[u8]) -> i64 {
    let (neg, digits) = match b.strip_prefix(b"-") {
        Some(rest) => (true, rest),
        None => (false, b),
    };
    let mut v: i64 = 0;
    for &c in digits {
        if !c.is_ascii_digit() {
            break;
        }
        v = v.saturating_mul(10).saturating_add(i64::from(c - b'0'));
    }
    if neg { -v } else { v }
}

fn text(b: &[u8]) -> String {
    b.to_str_lossy().into_owned()
}

/// Parses `git blame --porcelain` output.
pub fn parse_porcelain(out: &[u8]) -> Result<Blame, GitError> {
    let bad = |what: &str| {
        let mut m = String::from("unexpected git blame output: ");
        m.push_str(what);
        GitError::new(m)
    };
    let mut b = Blame::default();
    // Commit ids seen, sorted, with their index in `b.commits` (no hash map: hot crate).
    let mut ids: Vec<(Vec<u8>, u32)> = Vec::new();
    // The last path of each commit (porcelain names it once per commit and path).
    let mut last_path: Vec<u32> = Vec::new();
    let mut cur: Option<(u32, u32)> = None; // (commit, orig line) of the header being read
    let mut final_expected = 1u32;
    for line in out.split(|&c| c == b'\n') {
        if line.is_empty() {
            continue;
        }
        if line[0] == b'\t' {
            let (commit, orig) = cur.take().ok_or_else(|| bad("a line without a header"))?;
            b.lines.push(BlameLine {
                commit,
                orig_line: orig,
                path: last_path[commit as usize],
            });
            continue;
        }
        if cur.is_none() {
            // `<id> <orig> <final> [<count>]`
            let mut f = line.split(|&c| c == b' ');
            let id = f.next().unwrap_or_default();
            if !(id.len() == 40 || id.len() == 64) || !id.iter().all(u8::is_ascii_hexdigit) {
                return Err(bad("a header without a commit id"));
            }
            let orig = f
                .next()
                .and_then(num)
                .ok_or_else(|| bad("an original line"))?;
            let fin = f.next().and_then(num).ok_or_else(|| bad("a final line"))?;
            if fin != final_expected {
                return Err(bad("lines out of order"));
            }
            final_expected += 1;
            let ix = match ids.binary_search_by(|(k, _)| k.as_slice().cmp(id)) {
                Ok(i) => ids[i].1,
                Err(i) => {
                    let ix = b.commits.len() as u32;
                    ids.insert(i, (id.to_vec(), ix));
                    b.commits.push(BlameCommit {
                        id: text(id),
                        author: String::new(),
                        author_mail: String::new(),
                        author_time: 0,
                        author_tz: String::new(),
                        committer_time: 0,
                        summary: String::new(),
                        boundary: false,
                        previous: None,
                    });
                    last_path.push(u32::MAX);
                    ix
                }
            };
            cur = Some((ix, orig));
            continue;
        }
        let Some((commit, _)) = cur else { continue };
        let c = &mut b.commits[commit as usize];
        let (key, value) = match line.find_byte(b' ') {
            Some(i) => (&line[..i], &line[i + 1..]),
            None => (line, &line[line.len()..]),
        };
        match key {
            b"author" => c.author = text(value),
            b"author-mail" => {
                let v = value.strip_prefix(b"<").unwrap_or(value);
                c.author_mail = text(v.strip_suffix(b">").unwrap_or(v));
            }
            b"author-time" => c.author_time = int(value),
            b"author-tz" => c.author_tz = text(value),
            b"committer-time" => c.committer_time = int(value),
            b"summary" => c.summary = text(value),
            b"boundary" => c.boundary = true,
            b"previous" => {
                if let Some(i) = value.find_byte(b' ') {
                    c.previous = Some((text(&value[..i]), text(&value[i + 1..])));
                }
            }
            b"filename" => {
                let p = text(value);
                let ix = match b.paths.iter().position(|x| *x == p) {
                    Some(i) => i as u32,
                    None => {
                        b.paths.push(p);
                        (b.paths.len() - 1) as u32
                    }
                };
                last_path[commit as usize] = ix;
            }
            _ => {}
        }
    }
    if cur.is_some() {
        return Err(bad("a header without its line"));
    }
    if b.lines.iter().any(|l| l.path == u32::MAX) {
        return Err(bad("a commit without a file name"));
    }
    Ok(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_groups_repeats_and_uncommitted_lines() {
        let out = b"8b2ffa15bbd31c150e88fc4e2e768c9e42ab81d7 1 1 1\n\
author Iridis Test\nauthor-mail <test@example.invalid>\nauthor-time 1798005742\n\
author-tz +0000\ncommitter Iridis Test\ncommitter-mail <test@example.invalid>\n\
committer-time 1798005742\ncommitter-tz +0000\nsummary one\nboundary\nfilename f.txt\n\ta\n\
0000000000000000000000000000000000000000 2 2 1\nauthor External file (--contents)\n\
author-mail <external.file>\nauthor-time 1798005742\nauthor-tz +0000\n\
committer External file (--contents)\ncommitter-mail <external.file>\n\
committer-time 1798005742\ncommitter-tz +0000\nsummary Version of g.txt from standard input\n\
previous f089164da1ca0d7fef8d97dec1612e103360bffa g.txt\nfilename g.txt\n\tB\n\
8b2ffa15bbd31c150e88fc4e2e768c9e42ab81d7 3 3 1\n\tc\n\
0000000000000000000000000000000000000000 4 4 1\n\td\n";
        let b = parse_porcelain(out).unwrap();
        assert_eq!(b.lines.len(), 4);
        assert_eq!(b.commits.len(), 2);
        let first = b.commit_of(0).unwrap();
        assert_eq!(first.author, "Iridis Test");
        assert_eq!(first.author_mail, "test@example.invalid");
        assert!(first.boundary && !first.is_uncommitted());
        assert_eq!(b.paths[b.lines[2].path as usize], "f.txt");
        assert_eq!(b.lines[2].orig_line, 3);
        assert!(b.commit_of(3).unwrap().is_uncommitted());
        assert_eq!(b.paths[b.lines[3].path as usize], "g.txt");
        assert_eq!(
            b.commit_of(1)
                .unwrap()
                .previous
                .as_ref()
                .map(|p| p.1.as_str()),
            Some("g.txt")
        );
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse_porcelain(b"nope\n\tx\n").is_err());
        assert!(parse_porcelain(b"").unwrap().lines.is_empty());
    }
}
