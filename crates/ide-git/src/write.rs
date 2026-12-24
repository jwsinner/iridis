//! Changing the index and the working tree on the user's command (C-09b; ADRs 0812, 0813):
//! stage, unstage and discard whole files through `git`, and parts of a file (hunks or
//! lines) from the diff the user looked at.
//!
//! **Parts of a file.** The diff the view showed ([`FileDiff`], both texts in worktree
//! form) and the lines chosen give the new text directly ([`merge`]): no patch is applied,
//! so nothing can "fail to apply" and a single line works as well as a hunk. The request is
//! refused as [`ErrorKind::Stale`] when the index (or `HEAD`, or the file for a discard) no
//! longer has the text the diff was made from. Staging writes the blob with
//! `git hash-object -w --stdin --path=<file>` (git's own clean conversion: line endings,
//! `working-tree-encoding`, `ident`; drivers only when trusted) and points the index at it
//! with `git update-index --cacheinfo`. Discarding writes the file in place (atomic rename)
//! and runs no process.
//!
//! **Whole files.** `git add -A`, `git restore --staged` (`git rm --cached` before the
//! first commit), `git restore --worktree`, and `git clean -f -d` for untracked files. Paths
//! go through stdin (`--pathspec-from-file`) or in chunks after `--`, literally
//! (`--literal-pathspecs`).

use std::ffi::OsStr;
use std::path::Path;

use gix::bstr::{BStr, BString, ByteSlice};

use crate::cli::{Access, Cancel, GitCli, WRITE_TIMEOUT};
use crate::diff::{FileDiff, LineKind};
use crate::repo::{BaseRead, BaseSide, ErrorKind, GitError, Repo};

const BOM: &[u8] = b"\xEF\xBB\xBF";

/// Changed lines chosen in a diff: 1-based numbers of removed (old side) and added (new
/// side) lines. Context lines are never part of it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LineSelection {
    old: Vec<u32>,
    new: Vec<u32>,
}

impl LineSelection {
    /// Nothing chosen.
    pub fn new() -> LineSelection {
        LineSelection::default()
    }

    /// Every changed line of hunks `hunks` (indices into [`FileDiff::hunks`]).
    pub fn hunks(diff: &FileDiff, hunks: &[usize]) -> LineSelection {
        let mut s = LineSelection::new();
        for &h in hunks {
            if let Some(h) = diff.hunks().get(h) {
                s.add_span(diff, h.lines.start, h.lines.end.saturating_sub(1));
            }
        }
        s
    }

    /// Every changed line of the whole diff.
    pub fn all(diff: &FileDiff) -> LineSelection {
        let mut s = LineSelection::new();
        if !diff.lines().is_empty() {
            s.add_span(diff, 0, diff.lines().len() - 1);
        }
        s
    }

    /// Adds the changed lines among `diff.lines()[from..=to]` (display order).
    pub fn add_span(&mut self, diff: &FileDiff, from: usize, to: usize) {
        let lines = diff.lines();
        let (from, to) = (from.min(to), from.max(to));
        for l in lines.iter().take(to + 1).skip(from) {
            match (l.kind, l.old_line, l.new_line) {
                (LineKind::Removed, Some(o), _) => self.old.push(o),
                (LineKind::Added, _, Some(n)) => self.new.push(n),
                _ => {}
            }
        }
        self.normalise();
    }

    /// The changed lines an editor selection of new-side lines `first..=last` (1-based)
    /// touches: the added lines in the range, and the removed lines that sat right above,
    /// inside or right below it (a deletion between lines 4 and 5 goes with either).
    pub fn rows(diff: &FileDiff, first: u32, last: u32) -> LineSelection {
        let (first, last) = (first.min(last), first.max(last));
        let mut s = LineSelection::new();
        for h in diff.hunks() {
            // The new line above the current position (0: the top of the file); git puts a
            // deletion-only hunk's `new_start` on the line before it.
            let mut above = if h.new_len == 0 {
                h.new_start
            } else {
                h.new_start.saturating_sub(1)
            };
            for l in diff.lines().get(h.lines.clone()).unwrap_or_default() {
                match (l.kind, l.old_line, l.new_line) {
                    (LineKind::Added, _, Some(n)) => {
                        if (first..=last).contains(&n) {
                            s.new.push(n);
                        }
                        above = n;
                    }
                    (LineKind::Removed, Some(o), _) => {
                        if above + 1 >= first && above <= last {
                            s.old.push(o);
                        }
                    }
                    (_, _, Some(n)) => above = n,
                    _ => {}
                }
            }
        }
        s.normalise();
        s
    }

    /// Adds old line `n` (when it is a removed line, it takes part).
    pub fn add_old(&mut self, n: u32) {
        self.old.push(n);
        self.normalise();
    }

    /// Adds new line `n`.
    pub fn add_new(&mut self, n: u32) {
        self.new.push(n);
        self.normalise();
    }

    fn normalise(&mut self) {
        self.old.sort_unstable();
        self.old.dedup();
        self.new.sort_unstable();
        self.new.dedup();
    }

    /// Nothing chosen.
    pub fn is_empty(&self) -> bool {
        self.old.is_empty() && self.new.is_empty()
    }

    /// Whether old line `n` is chosen.
    pub fn has_old(&self, n: u32) -> bool {
        self.old.binary_search(&n).is_ok()
    }

    /// Whether new line `n` is chosen.
    pub fn has_new(&self, n: u32) -> bool {
        self.new.binary_search(&n).is_ok()
    }

    /// How many changed lines of `diff` it covers.
    pub fn count_in(&self, diff: &FileDiff) -> usize {
        diff.lines()
            .iter()
            .filter(|l| match (l.kind, l.old_line, l.new_line) {
                (LineKind::Removed, Some(o), _) => self.has_old(o),
                (LineKind::Added, _, Some(n)) => self.has_new(n),
                _ => false,
            })
            .count()
    }
}

/// The hunk of `diff` at new-side line `row` (1-based): the one whose new lines contain
/// it, else a deletion right above or below it.
pub fn hunk_at_new_line(diff: &FileDiff, row: u32) -> Option<usize> {
    let hs = diff.hunks();
    hs.iter()
        .position(|h| h.new_len > 0 && row >= h.new_start && row < h.new_start + h.new_len)
        .or_else(|| {
            hs.iter()
                .position(|h| h.new_len == 0 && (row == h.new_start || row == h.new_start + 1))
        })
}

/// The old-side line that new-side line `row` (1-based) stands for: the same line moved by
/// the hunks above it, or the hunk's first old line when `row` is one of its added lines
/// (an editor line → its line in the index, to find the staged hunk there).
pub fn old_line_of(diff: &FileDiff, row: u32) -> u32 {
    let mut delta: i64 = 0;
    for h in diff.hunks() {
        let new_end = h.new_start + h.new_len;
        if h.new_len > 0 && row >= h.new_start && row < new_end {
            return h.old_start.max(1);
        }
        let past = if h.new_len == 0 {
            row > h.new_start
        } else {
            row >= new_end
        };
        if !past {
            break;
        }
        delta += i64::from(h.old_len) - i64::from(h.new_len);
    }
    (i64::from(row) + delta).max(1) as u32
}

/// The old text with the chosen changes applied (`invert = false`: what staging the
/// selection makes of the index), or the new text with the chosen changes undone
/// (`invert = true`: unstaging or discarding them).
pub fn merge(diff: &FileDiff, sel: &LineSelection, invert: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(diff.old_text().len().max(diff.new_text().len()));
    let push = |out: &mut Vec<u8>, line: &[u8]| {
        if !out.is_empty() && !out.ends_with(b"\n") && !line.is_empty() {
            out.push(b'\n');
        }
        out.extend_from_slice(line);
    };
    let mut next_old = 1u32;
    let copy_to = |out: &mut Vec<u8>, next_old: &mut u32, end: u32| {
        while *next_old < end && *next_old <= diff.old_len() {
            push(out, diff.old_line(*next_old));
            *next_old += 1;
        }
    };
    for h in diff.hunks() {
        let first = if h.old_len == 0 {
            h.old_start + 1
        } else {
            h.old_start
        };
        copy_to(&mut out, &mut next_old, first);
        for l in &diff.lines()[h.lines.clone()] {
            match (l.kind, l.old_line, l.new_line) {
                (LineKind::Context, Some(o), _) => {
                    copy_to(&mut out, &mut next_old, o);
                    push(&mut out, diff.old_line(o));
                    next_old = o + 1;
                }
                (LineKind::Removed, Some(o), _) => {
                    copy_to(&mut out, &mut next_old, o);
                    next_old = o + 1;
                    if sel.has_old(o) == invert {
                        push(&mut out, diff.old_line(o));
                    }
                }
                (LineKind::Added, _, Some(n)) if sel.has_new(n) != invert => {
                    push(&mut out, diff.text(l));
                }
                _ => {}
            }
        }
    }
    copy_to(&mut out, &mut next_old, u32::MAX);
    out
}

fn rel_of(repo: &Repo, abs: &Path) -> Result<BString, GitError> {
    repo.rel_path(abs).ok_or_else(|| {
        let mut m = String::from("not in the working tree: ");
        m.push_str(&abs.to_string_lossy());
        GitError::new(m)
    })
}

/// The text of `side` in worktree form, its BOM flag, or an error saying why there is none.
fn side_text(repo: &Repo, abs: &Path, side: BaseSide) -> Result<(Vec<u8>, bool), GitError> {
    match repo.read_base(abs, side)? {
        BaseRead::Text(b) => Ok((b.lines.bytes().to_vec(), b.bom)),
        BaseRead::Missing => Ok((Vec::new(), false)),
        BaseRead::Conflicted => Err(GitError::new(
            "the file has merge conflicts; resolve them before staging parts of it",
        )),
        BaseRead::Binary | BaseRead::NotAFile => Err(GitError::new(
            "parts of a binary file or a link cannot be staged; stage the whole file",
        )),
    }
}

fn stale(what: &str) -> GitError {
    let mut m = String::from(what);
    m.push_str(" changed since this diff was made; it has been refreshed, try again");
    GitError::with_kind(ErrorKind::Stale, m)
}

/// Stages the chosen lines of `diff`, the diff of the index against the working copy (or
/// the open buffer) of `abs`.
pub fn stage_selection(
    cli: &GitCli,
    repo: &Repo,
    abs: &Path,
    diff: &FileDiff,
    sel: &LineSelection,
    cancel: &Cancel,
) -> Result<(), GitError> {
    let rel = rel_of(repo, abs)?;
    let (index, bom) = side_text(repo, abs, BaseSide::Index)?;
    if index != diff.old_text() {
        return Err(stale("The staged version"));
    }
    let cli = &cli.prepare(cancel)?;
    let entry = repo.index_entry(rel.as_bstr())?;
    let bom = bom || (entry.is_none() && starts_with_bom(abs));
    let mut text = merge(diff, sel, false);
    if bom {
        text.splice(0..0, BOM.iter().copied());
    }
    let mode = match entry {
        Some((_, m)) => m,
        None => worktree_mode(abs),
    };
    write_index_blob(cli, repo, rel.as_bstr(), mode, &text, cancel)
}

/// Unstages the chosen lines of `diff`, the diff of `HEAD` against the index of `abs`.
pub fn unstage_selection(
    cli: &GitCli,
    repo: &Repo,
    abs: &Path,
    diff: &FileDiff,
    sel: &LineSelection,
    cancel: &Cancel,
) -> Result<(), GitError> {
    let rel = rel_of(repo, abs)?;
    let (head, _) = side_text(repo, abs, BaseSide::Head)?;
    let (index, bom) = side_text(repo, abs, BaseSide::Index)?;
    if head != diff.old_text() || index != diff.new_text() {
        return Err(stale("The staged version"));
    }
    let Some((_, mode)) = repo.index_entry(rel.as_bstr())? else {
        return Err(stale("The staged version"));
    };
    let cli = &cli.prepare(cancel)?;
    let text = merge(diff, sel, true);
    if text.is_empty() && matches!(repo.read_base(abs, BaseSide::Head)?, BaseRead::Missing) {
        // A new file with every line unstaged is not staged at all.
        let r = rel.to_str_lossy();
        // `-f`: only the index entry goes (`--cached`), whatever the file holds.
        let args = ["rm", "--cached", "-f", "-q", "--", r.as_ref()];
        cli.run_ok(Access::Write, &literal(&args), None, WRITE_TIMEOUT, cancel)?;
        return Ok(());
    }
    let mut text = text;
    if bom {
        text.splice(0..0, BOM.iter().copied());
    }
    write_index_blob(cli, repo, rel.as_bstr(), mode, &text, cancel)
}

/// Discards the chosen lines of `diff`, the diff of the index against the file on disk:
/// writes the file with them undone. Runs no process.
pub fn discard_selection(
    repo: &Repo,
    abs: &Path,
    diff: &FileDiff,
    sel: &LineSelection,
) -> Result<(), GitError> {
    let (index, _) = side_text(repo, abs, BaseSide::Index)?;
    if index != diff.old_text() {
        return Err(stale("The staged version"));
    }
    let disk = std::fs::read(abs).map_err(|e| GitError::new(e.to_string()))?;
    let (bom, body) = match disk.strip_prefix(BOM) {
        Some(rest) => (true, rest),
        None => (false, &disk[..]),
    };
    // The diff saw the file in checkout form (JB-24); write it back in the file's own.
    let form = rel_of(repo, abs)
        .ok()
        .and_then(|rel| repo.checkout_form(rel.as_ref(), body));
    if form.as_deref().unwrap_or(body) != diff.new_text() {
        return Err(stale("The file"));
    }
    let mut text = merge(diff, sel, true);
    if form.is_some() {
        text = same_endings_as(&text, body).ok_or_else(|| {
            GitError::new(
                "the file mixes line endings that git converts; discard the whole file, or \
                 the lines in the editor",
            )
        })?;
    }
    if bom {
        text.splice(0..0, BOM.iter().copied());
    }
    write_atomic(abs, &text)
}

/// `text` with the line endings `like` uses throughout (all LF or all CRLF); `None` when
/// `like` mixes them. A diff under git's end-of-line conversion is in checkout form
/// (JB-24); text written back into a file or buffer takes that file's own endings.
pub fn same_endings_as(text: &[u8], like: &[u8]) -> Option<Vec<u8>> {
    let lf = memchr::memchr_iter(b'\n', like).count();
    let crlf = memchr::memmem::find_iter(like, b"\r\n").count();
    let lf_only = |t: &[u8]| {
        let mut out = Vec::with_capacity(t.len());
        for (i, &b) in t.iter().enumerate() {
            if !(b == b'\r' && t.get(i + 1) == Some(&b'\n')) {
                out.push(b);
            }
        }
        out
    };
    if crlf == 0 {
        return Some(lf_only(text));
    }
    if crlf == lf {
        let mut out = Vec::with_capacity(text.len() + text.len() / 32);
        for b in lf_only(text) {
            if b == b'\n' {
                out.push(b'\r');
            }
            out.push(b);
        }
        return Some(out);
    }
    None
}

fn starts_with_bom(abs: &Path) -> bool {
    use std::io::Read as _;
    let mut b = [0u8; 3];
    std::fs::File::open(abs)
        .and_then(|mut f| f.read_exact(&mut b))
        .is_ok()
        && b == BOM
}

/// `0o100755` for an executable file on Unix, else `0o100644`.
fn worktree_mode(abs: &Path) -> u32 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        if std::fs::metadata(abs).is_ok_and(|m| m.permissions().mode() & 0o111 != 0) {
            return 0o100755;
        }
    }
    let _ = abs;
    0o100644
}

/// Discarded lines are written through the one safe writer (ADR 1070): `fsync` and a
/// folder `fsync`, symbolic links followed, hard links and owner kept, a read-only file
/// refused.
fn write_atomic(abs: &Path, bytes: &[u8]) -> Result<(), GitError> {
    const OPTS: ide_write::Options = ide_write::Options::new("iridis-git");
    if !abs.exists() {
        return Err(GitError::new("the file no longer exists"));
    }
    ide_write::write(abs, bytes, &OPTS)
        .map(|_| ())
        .map_err(|e| GitError::new(ide_write::describe(&e)))
}

/// Writes `text` as a blob (git's clean conversion for `rel`, as `git add` would apply it)
/// and stages it at `rel` with `mode`.
fn write_index_blob(
    cli: &GitCli,
    repo: &Repo,
    rel: &BStr,
    mode: u32,
    text: &[u8],
    cancel: &Cancel,
) -> Result<(), GitError> {
    let r = rel.to_str_lossy();
    let mut path_arg = String::from("--path=");
    path_arg.push_str(&r);
    // `hash-object --path` converts without looking at the index, so it would normalise a
    // file `git add` leaves alone, and one staged hunk would rewrite every line (JB-24).
    let filters = if keeps_index_crlf(cli, repo, rel, cancel)? {
        OsStr::new("--no-filters")
    } else {
        OsStr::new(&path_arg)
    };
    let out = cli.run_ok(
        Access::Write,
        &[
            OsStr::new("hash-object"),
            OsStr::new("-w"),
            OsStr::new("--stdin"),
            filters,
        ],
        Some(text),
        WRITE_TIMEOUT,
        cancel,
    )?;
    let oid = out.stdout_text().trim().to_owned();
    if oid.len() < 40 || !oid.bytes().all(|b| b.is_ascii_hexdigit()) {
        let mut m = String::from("git hash-object printed no object id: ");
        m.push_str(&oid);
        return Err(GitError::new(m));
    }
    let mut info = String::new();
    push_octal(&mut info, mode);
    info.push(',');
    info.push_str(&oid);
    info.push(',');
    info.push_str(&r);
    cli.run_ok(
        Access::Write,
        &[
            OsStr::new("update-index"),
            OsStr::new("--add"),
            OsStr::new("--cacheinfo"),
            OsStr::new(&info),
        ],
        None,
        WRITE_TIMEOUT,
        cancel,
    )?;
    Ok(())
}

/// git's "safer autocrlf" (`convert.c`): under `text=auto`, or `core.autocrlf` true or
/// input with no `text`/`eol` attribute, `git add` stores a file whose index blob already
/// has a carriage return as it is. Then the staged text, already in that form (checkout
/// does not convert such a blob either), is hashed without filters. Two short reads, and
/// only for a file whose index blob has a CR.
fn keeps_index_crlf(
    cli: &GitCli,
    repo: &Repo,
    rel: &BStr,
    cancel: &Cancel,
) -> Result<bool, GitError> {
    if !repo.index_blob_has_cr(rel) {
        return Ok(false);
    }
    let r = rel.to_str_lossy();
    let out = cli.run_ok(
        Access::Read,
        &literal(&[
            "check-attr",
            "-z",
            "text",
            "eol",
            "filter",
            "--",
            r.as_ref(),
        ]),
        None,
        WRITE_TIMEOUT,
        cancel,
    )?;
    let attrs = parse_check_attr(&out.stdout);
    let get = |name: &str| {
        attrs
            .iter()
            .find(|(k, _)| k == name)
            .map_or("unspecified", |(_, v)| v.as_str())
    };
    if get("filter") != "unspecified" && get("filter") != "unset" {
        return Ok(false);
    }
    Ok(match get("text") {
        "auto" => true,
        "unspecified" if get("eol") == "unspecified" => {
            let out = cli.run(
                Access::Read,
                &literal(&["config", "--get", "core.autocrlf"]),
                None,
                WRITE_TIMEOUT,
                cancel,
            )?;
            let v = out.stdout_text().trim().to_ascii_lowercase();
            matches!(v.as_str(), "true" | "input" | "yes" | "on" | "1")
        }
        _ => false,
    })
}

/// `git check-attr -z` output: `path NUL attribute NUL value NUL`, repeated.
fn parse_check_attr(out: &[u8]) -> Vec<(String, String)> {
    let parts: Vec<&[u8]> = out.split(|b| *b == 0).collect();
    parts
        .as_chunks::<3>()
        .0
        .iter()
        .map(|c| {
            (
                String::from_utf8_lossy(c[1]).into_owned(),
                String::from_utf8_lossy(c[2]).into_owned(),
            )
        })
        .collect()
}

fn push_octal(s: &mut String, mut v: u32) {
    let mut digits = [0u8; 11];
    let mut n = 0;
    loop {
        digits[n] = b'0' + (v & 7) as u8;
        n += 1;
        v >>= 3;
        if v == 0 {
            break;
        }
    }
    for &d in digits[..n].iter().rev() {
        s.push(d as char);
    }
}

/// `--literal-pathspecs` before the subcommand.
fn literal<'a>(args: &'a [&'a str]) -> Vec<&'a OsStr> {
    let mut v = vec![OsStr::new("--literal-pathspecs")];
    v.extend(args.iter().map(OsStr::new));
    v
}

/// NUL-separated paths for `--pathspec-from-file=- --pathspec-file-nul`.
fn nul_paths(paths: &[BString]) -> Vec<u8> {
    let mut v = Vec::new();
    for p in paths {
        v.extend_from_slice(p);
        v.push(0);
    }
    v
}

/// Runs `args… -- <paths>` in chunks short enough for any OS's command line.
fn chunked(
    cli: &GitCli,
    args: &[&str],
    paths: &[BString],
    cancel: &Cancel,
) -> Result<(), GitError> {
    const MAX: usize = 24 * 1024;
    let mut at = 0;
    while at < paths.len() {
        let mut len = 0;
        let mut end = at;
        while end < paths.len() && (end == at || len + paths[end].len() + 1 < MAX) {
            len += paths[end].len() + 1;
            end += 1;
        }
        let strs: Vec<String> = paths[at..end]
            .iter()
            .map(|p| p.to_str_lossy().into_owned())
            .collect();
        let mut v: Vec<&OsStr> = literal(args);
        v.push(OsStr::new("--"));
        v.extend(strs.iter().map(OsStr::new));
        cli.run_ok(Access::Write, &v, None, WRITE_TIMEOUT, cancel)?;
        at = end;
    }
    Ok(())
}

/// Stages whole paths (new, changed and deleted files): `git add -A`.
///
/// The paths come from the last status, which can be a moment old: a file in it may be gone
/// from the disk since. `git add` refuses the whole command when one path matches nothing
/// (an untracked file deleted again: batch P's soak, Stage All just after a refactoring was
/// undone; ADR 1173), so paths missing on disk go to `git rm --cached --ignore-unmatch`
/// instead: a tracked one has its deletion staged, a vanished untracked one is skipped.
pub fn stage_paths(cli: &GitCli, paths: &[BString], cancel: &Cancel) -> Result<(), GitError> {
    if paths.is_empty() {
        return Ok(());
    }
    let (present, missing): (Vec<BString>, Vec<BString>) = paths
        .iter()
        .cloned()
        .partition(|p| on_disk(cli.workdir(), p.as_bstr()));
    if !present.is_empty() {
        let args = literal(&["add", "-A", "--pathspec-from-file=-", "--pathspec-file-nul"]);
        cli.run_ok(
            Access::Write,
            &args,
            Some(&nul_paths(&present)),
            WRITE_TIMEOUT,
            cancel,
        )?;
    }
    if !missing.is_empty() {
        let args = literal(&[
            "rm",
            "--cached",
            "-q",
            "--ignore-unmatch",
            "--pathspec-from-file=-",
            "--pathspec-file-nul",
        ]);
        cli.run_ok(
            Access::Write,
            &args,
            Some(&nul_paths(&missing)),
            WRITE_TIMEOUT,
            cancel,
        )?;
    }
    Ok(())
}

/// Whether `rel` (relative to the working tree) exists, a broken link included. A path
/// that is not valid for this OS counts as present: `git add` judges it.
///
/// Only "not found" (or a parent that is now a file) means gone: a path that can't be looked
/// at (a folder made unreadable since the status, an I/O error) is left to `git add`, which
/// stages nothing for it. Taking it as gone staged a deletion of a file still on disk.
fn on_disk(workdir: &Path, rel: &BStr) -> bool {
    match rel.to_path() {
        Ok(p) => match workdir.join(p).symlink_metadata() {
            Ok(_) => true,
            Err(e) => !matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ),
        },
        Err(_) => true,
    }
}

/// Unstages whole paths (a staged rename needs both its paths): `git restore --staged`, or
/// `git rm --cached` before the first commit.
pub fn unstage_paths(
    cli: &GitCli,
    repo: &Repo,
    paths: &[BString],
    cancel: &Cancel,
) -> Result<(), GitError> {
    if paths.is_empty() {
        return Ok(());
    }
    let cli = &cli.prepare(cancel)?;
    if repo.has_head() {
        let args = literal(&[
            "restore",
            "--staged",
            "--pathspec-from-file=-",
            "--pathspec-file-nul",
        ]);
        cli.run_ok(
            Access::Write,
            &args,
            Some(&nul_paths(paths)),
            WRITE_TIMEOUT,
            cancel,
        )?;
        Ok(())
    } else {
        chunked(
            cli,
            &["rm", "--cached", "-f", "-r", "-q", "--ignore-unmatch"],
            paths,
            cancel,
        )
    }
}

/// Discards the working tree changes of whole paths: tracked ones are restored from the
/// index (`git restore --worktree`), untracked ones (files or folders) are deleted
/// (`git clean -f -d`, which leaves ignored files and nested repositories alone).
pub fn discard_paths(
    cli: &GitCli,
    tracked: &[BString],
    untracked: &[BString],
    cancel: &Cancel,
) -> Result<(), GitError> {
    let cli = &cli.prepare(cancel)?;
    if !tracked.is_empty() {
        let args = literal(&[
            "restore",
            "--worktree",
            "--pathspec-from-file=-",
            "--pathspec-file-nul",
        ]);
        cli.run_ok(
            Access::Write,
            &args,
            Some(&nul_paths(tracked)),
            WRITE_TIMEOUT,
            cancel,
        )?;
    }
    if !untracked.is_empty() {
        chunked(cli, &["clean", "-f", "-d", "-q"], untracked, cancel)?;
    }
    Ok(())
}

/// Discarding with untracked paths moved to the system trash (VSC-19; ADR 1093): what
/// went, and what could not go (left in place; the caller asks before deleting it).
#[derive(Debug, Default)]
pub struct TrashedDiscard {
    /// Untracked files and folders now in the trash.
    pub trashed: Vec<ide_fs::delete::TrashedItem>,
    /// Untracked paths (repository-relative) that could not go to the trash, and why.
    pub not_trashed: Vec<(BString, ide_fs::delete::TrashError)>,
}

/// [`discard_paths`], except that the untracked files and folders are moved to the trash
/// instead of deleted: exactly what `git clean -f -d` would remove ([`clean_candidates`]:
/// ignored files and nested repositories stay). Tracked paths are restored from the index
/// as before; git has their content.
pub fn discard_paths_to_trash(
    cli: &GitCli,
    tracked: &[BString],
    untracked: &[BString],
    trash: &ide_fs::delete::Trash,
    cancel: &Cancel,
) -> Result<TrashedDiscard, GitError> {
    let cli = &cli.prepare(cancel)?;
    discard_paths(cli, tracked, &[], cancel)?;
    let mut out = TrashedDiscard::default();
    if untracked.is_empty() {
        return Ok(out);
    }
    for rel in clean_candidates(cli, untracked, cancel)? {
        let Ok(rel_path) = gix::path::from_bstr(rel.as_bstr()) else {
            out.not_trashed.push((
                rel,
                ide_fs::delete::TrashError::Unavailable("its name is not a valid path".into()),
            ));
            continue;
        };
        let abs = cli.workdir().join(rel_path);
        match trash.put(&abs) {
            Ok(item) => out.trashed.push(item),
            Err(ide_fs::delete::TrashError::Gone) => {}
            Err(e) => out.not_trashed.push((rel, e)),
        }
    }
    Ok(out)
}

/// What `git clean -f -d` would remove for these untracked paths (its dry run, `-n`),
/// repository-relative, folders without their trailing `/`.
pub fn clean_candidates(
    cli: &GitCli,
    untracked: &[BString],
    cancel: &Cancel,
) -> Result<Vec<BString>, GitError> {
    const MAX: usize = 24 * 1024;
    let mut found = Vec::new();
    let mut at = 0;
    while at < untracked.len() {
        let mut len = 0;
        let mut end = at;
        while end < untracked.len() && (end == at || len + untracked[end].len() + 1 < MAX) {
            len += untracked[end].len() + 1;
            end += 1;
        }
        let strs: Vec<String> = untracked[at..end]
            .iter()
            .map(|p| p.to_str_lossy().into_owned())
            .collect();
        let mut v: Vec<&OsStr> = literal(&["clean", "-n", "-d"]);
        v.push(OsStr::new("--"));
        v.extend(strs.iter().map(OsStr::new));
        let out = cli.run_ok(Access::Read, &v, None, WRITE_TIMEOUT, cancel)?;
        for line in out.stdout.lines() {
            if let Some(p) = line.strip_prefix(b"Would remove ") {
                let mut p = unquote(p);
                if p.ends_with(b"/") {
                    p.pop();
                }
                if !p.is_empty() {
                    found.push(p);
                }
            }
        }
        at = end;
    }
    Ok(found)
}

/// A path as git prints it: as is, or in double quotes with C escapes (`\"`, `\\`,
/// `\t`, `\n`, octal bytes) when it has unusual characters.
fn unquote(p: &[u8]) -> BString {
    let Some(inner) = p.strip_prefix(b"\"").and_then(|q| q.strip_suffix(b"\"")) else {
        return BString::from(p);
    };
    let mut out = Vec::with_capacity(inner.len());
    let mut i = 0;
    while i < inner.len() {
        let c = inner[i];
        if c != b'\\' || i + 1 >= inner.len() {
            out.push(c);
            i += 1;
            continue;
        }
        let e = inner[i + 1];
        let simple = match e {
            b'a' => Some(7),
            b'b' => Some(8),
            b't' => Some(b'\t'),
            b'n' => Some(b'\n'),
            b'v' => Some(11),
            b'f' => Some(12),
            b'r' => Some(b'\r'),
            b'"' => Some(b'"'),
            b'\\' => Some(b'\\'),
            _ => None,
        };
        if let Some(b) = simple {
            out.push(b);
            i += 2;
        } else if i + 3 < inner.len()
            && inner[i + 1..i + 4]
                .iter()
                .all(|d| (b'0'..=b'7').contains(d))
        {
            let v = (inner[i + 1] - b'0') as u32 * 64
                + (inner[i + 2] - b'0') as u32 * 8
                + (inner[i + 3] - b'0') as u32;
            out.push(v as u8);
            i += 4;
        } else {
            out.push(c);
            i += 1;
        }
    }
    BString::from(out)
}

#[cfg(test)]
#[allow(clippy::disallowed_macros)] // HOT-OK: tests only
mod tests {
    /// VSC-02/03, JB-15 (ADR 1070): this writer goes through ide-write. A write that cannot
    /// finish (RLIMIT_FSIZE in a child, standing in for a full disk) leaves the file; a
    /// symbolic link is written through and kept; a read-only file is refused.
    #[cfg(unix)]
    #[test]
    fn safe_write_full_disk_keeps_the_file() {
        ide_write::fault::in_child("write::tests::safe_write_full_disk_keeps_the_file", || {
            let d = std::env::temp_dir().join(format!("hh-safe-git-full-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            let p = d.join("big.ex");
            let original = vec![b'o'; 88_000];
            std::fs::write(&p, &original).unwrap();
            ide_write::fault::limit_file_size(32_768);
            let text = "n".repeat(90_000);
            let r = write_atomic(&p, text.as_bytes());
            let now = std::fs::read(&p).unwrap();
            let _ = std::fs::remove_dir_all(&d);
            assert!(r.is_err(), "the write cannot fit");
            assert!(now == original, "the file is now {} bytes", now.len());
        });
    }

    #[cfg(unix)]
    #[test]
    fn safe_write_symlink_and_read_only() {
        use std::os::unix::fs::PermissionsExt as _;
        let d = std::env::temp_dir().join(format!("hh-safe-git-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("real")).unwrap();
        let real = d.join("real/a.ex");
        std::fs::write(&real, "old\n").unwrap();
        let link = d.join("a.ex");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let text = "new\n".to_owned();
        let r = write_atomic(&link, text.as_bytes());
        assert!(r.is_ok());
        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "new\n");
        let ro = d.join("ro.ex");
        std::fs::write(&ro, "ro\n").unwrap();
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o444)).unwrap();
        let text = "changed\n".to_owned();
        let r = write_atomic(&ro, text.as_bytes());
        let now = std::fs::read_to_string(&ro).unwrap();
        let _ = std::fs::remove_dir_all(&d);
        assert!(r.is_err(), "a read-only file is refused");
        assert_eq!(now, "ro\n");
    }

    use super::*;
    use crate::diff::DiffOptions;

    fn d(old: &str, new: &str, context: u32) -> FileDiff {
        FileDiff::compute(
            old.as_bytes(),
            new.as_bytes(),
            DiffOptions {
                context,
                ..DiffOptions::default()
            },
        )
    }

    fn m(diff: &FileDiff, sel: &LineSelection, invert: bool) -> String {
        String::from_utf8(merge(diff, sel, invert)).unwrap()
    }

    #[test]
    fn clean_output_paths_unquote() {
        assert_eq!(unquote(b"lib/a b.ex"), "lib/a b.ex");
        assert_eq!(unquote(br#""u/sp ace\"q""#), "u/sp ace\"q");
        assert_eq!(unquote(br#""a\tb\\c""#), "a\tb\\c");
        assert_eq!(unquote(br#""na\303\257ve""#), "naïve");
    }

    #[test]
    fn new_lines_map_to_old_ones() {
        let diff = d("1\n2\n3\n5\n6\n", "1\nTWO\n3\n4\n6\n", 0);
        assert_eq!(old_line_of(&diff, 3), 3);
        assert_eq!(old_line_of(&diff, 5), 5);
        let diff = d("a\nb\n", "a\nx\ny\nb\n", 0);
        assert_eq!(old_line_of(&diff, 4), 2);
        assert_eq!(old_line_of(&diff, 2), 1);
        let diff = d("a\nx\ny\nb\n", "a\nb\n", 0);
        assert_eq!(old_line_of(&diff, 2), 4);
        assert_eq!(old_line_of(&diff, 1), 1);
    }

    #[test]
    fn editor_rows_pick_their_changes() {
        // Line 2 changed, line 4 inserted, old line 5 deleted (between new 5 and 6).
        let diff = d("1\n2\n3\n5\n6\n", "1\nTWO\n3\n4\n6\n", 0);
        let s = LineSelection::rows(&diff, 2, 2);
        assert_eq!(m(&diff, &s, false), "1\nTWO\n3\n5\n6\n");
        let s = LineSelection::rows(&diff, 4, 4);
        assert_eq!(m(&diff, &s, false), "1\n2\n3\n4\n6\n");
        // Line 1 alone touches the removal of old 2 (right below it), nothing else.
        let s = LineSelection::rows(&diff, 1, 1);
        assert_eq!(m(&diff, &s, false), "1\n3\n5\n6\n");
        let s = LineSelection::rows(&diff, 5, 1);
        assert_eq!(m(&diff, &s, false), "1\nTWO\n3\n4\n6\n");
    }

    #[test]
    fn all_or_nothing_gives_either_side() {
        for (old, new) in [
            ("a\nb\nc\n", "a\nB\nc\nd\n"),
            ("", "x\ny\n"),
            ("x\ny\n", ""),
            ("x", "x\n"),
            ("a\nb", "a\nc"),
            (
                "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n",
                "0\n1\n2\n3\n4\nfive\n6\n7\n8\n9\n10\n11\n",
            ),
        ] {
            for ctx in [0, 3] {
                let diff = d(old, new, ctx);
                let all = LineSelection::all(&diff);
                let none = LineSelection::new();
                assert_eq!(m(&diff, &all, false), new, "{old:?} {new:?} {ctx}");
                assert_eq!(m(&diff, &none, false), old);
                assert_eq!(m(&diff, &all, true), old);
                assert_eq!(m(&diff, &none, true), new);
            }
        }
    }

    #[test]
    fn one_hunk_or_one_line() {
        let old = "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n";
        let new = "1\nTWO\n3\n4\n5\n6\n7\n8\nNINE\n10\n";
        let diff = d(old, new, 0);
        assert_eq!(diff.hunks().len(), 2);
        let first = LineSelection::hunks(&diff, &[0]);
        assert_eq!(m(&diff, &first, false), "1\nTWO\n3\n4\n5\n6\n7\n8\n9\n10\n");
        assert_eq!(m(&diff, &first, true), "1\n2\n3\n4\n5\n6\n7\n8\nNINE\n10\n");
        // Only the added line of the first change: both lines end up there.
        let mut s = LineSelection::new();
        s.add_new(2);
        assert_eq!(m(&diff, &s, false), "1\n2\nTWO\n3\n4\n5\n6\n7\n8\n9\n10\n");
        // Only the removed line.
        let mut s = LineSelection::new();
        s.add_old(9);
        assert_eq!(m(&diff, &s, false), "1\n2\n3\n4\n5\n6\n7\n8\n10\n");
        assert_eq!(hunk_at_new_line(&diff, 9), Some(1));
        assert_eq!(hunk_at_new_line(&diff, 5), None);
    }

    #[test]
    fn insertions_and_deletions_keep_their_place() {
        let diff = d("a\nb\nc\n", "a\nb\nNEW\nc\n", 0);
        assert_eq!(diff.hunks()[0].old_len, 0);
        let all = LineSelection::all(&diff);
        assert_eq!(m(&diff, &all, false), "a\nb\nNEW\nc\n");
        let diff = d("a\nb\nc\n", "a\nc\n", 0);
        assert_eq!(hunk_at_new_line(&diff, 1), Some(0));
        assert_eq!(m(&diff, &LineSelection::all(&diff), false), "a\nc\n");
        // A line added after a last line with no newline gets one.
        let diff = d("a", "a\nb\n", 0);
        let mut s = LineSelection::new();
        s.add_new(2);
        assert_eq!(m(&diff, &s, false), "a\nb\n");
    }

    #[test]
    fn octal_modes() {
        let mut s = String::new();
        push_octal(&mut s, 0o100755);
        assert_eq!(s, "100755");
    }
}
