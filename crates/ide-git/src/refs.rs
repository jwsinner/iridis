//! Branches, history and the remote commands (C-09b; ADRs 0816, 0817): list branches with
//! their upstream and ahead/behind counts (`git for-each-ref`), switch and create
//! (`git switch`), a commit list (`git log`), one commit's patch (`git show`), and the
//! command lines the terminal runs for fetch, pull and push (credentials stay with git's
//! own helpers and prompts; Iridis never sees them).

use std::ffi::OsStr;

use gix::bstr::{BStr, ByteSlice};

use crate::cli::{Access, Cancel, GitCli, READ_TIMEOUT, WRITE_TIMEOUT};
use crate::repo::GitError;

/// One local or remote-tracking branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Branch {
    /// `main`, or `origin/main` for a remote-tracking branch.
    pub name: String,
    /// A remote-tracking branch (`refs/remotes/…`).
    pub remote: bool,
    /// `HEAD` is this branch.
    pub current: bool,
    /// Its upstream (`origin/main`), for local branches.
    pub upstream: Option<String>,
    /// Commits on the branch and not on its upstream.
    pub ahead: u32,
    /// Commits on the upstream and not on the branch.
    pub behind: u32,
    /// The upstream is configured but no longer exists.
    pub gone: bool,
    /// The tip's committer time (seconds since the epoch).
    pub time: i64,
    /// The tip's subject.
    pub subject: String,
}

/// Local branches first (current first, then most recent), then remote-tracking ones.
pub fn branches(cli: &GitCli, cancel: &Cancel) -> Result<Vec<Branch>, GitError> {
    let format = "--format=%(refname)%00%(HEAD)%00%(upstream:short)%00%(upstream:track,nobracket)%00%(committerdate:unix)%00%(subject)";
    let out = cli.run_ok(
        Access::Read,
        &[
            OsStr::new("for-each-ref"),
            OsStr::new(format),
            OsStr::new("refs/heads"),
            OsStr::new("refs/remotes"),
        ],
        None,
        READ_TIMEOUT,
        cancel,
    )?;
    let mut v = parse_branches(&out.stdout);
    v.sort_by(|a, b| {
        (a.remote, !a.current, -a.time, &a.name).cmp(&(b.remote, !b.current, -b.time, &b.name))
    });
    Ok(v)
}

/// Parses the `for-each-ref` lines of [`branches`].
pub fn parse_branches(out: &[u8]) -> Vec<Branch> {
    let mut v = Vec::new();
    for line in out.split(|&c| c == b'\n') {
        let f: Vec<&[u8]> = line.split(|&c| c == 0).collect();
        if f.len() < 6 {
            continue;
        }
        let refname = f[0].to_str_lossy();
        let (name, remote) = if let Some(n) = refname.strip_prefix("refs/heads/") {
            (n.to_owned(), false)
        } else if let Some(n) = refname.strip_prefix("refs/remotes/") {
            // `origin/HEAD` is an alias, not a branch.
            if n.ends_with("/HEAD") {
                continue;
            }
            (n.to_owned(), true)
        } else {
            continue;
        };
        let track = f[3].to_str_lossy();
        let mut ahead = 0;
        let mut behind = 0;
        let mut gone = false;
        for part in track.split(',').map(str::trim) {
            if let Some(n) = part.strip_prefix("ahead ") {
                ahead = n.parse().unwrap_or(0);
            } else if let Some(n) = part.strip_prefix("behind ") {
                behind = n.parse().unwrap_or(0);
            } else if part == "gone" {
                gone = true;
            }
        }
        let upstream = (!f[2].is_empty()).then(|| f[2].to_str_lossy().into_owned());
        v.push(Branch {
            name,
            remote,
            current: f[1] == b"*",
            upstream,
            ahead,
            behind,
            gone,
            time: f[4].to_str_lossy().trim().parse().unwrap_or(0),
            subject: f[5].to_str_lossy().into_owned(),
        });
    }
    v
}

/// Whether `name` is a valid new branch name (`git check-ref-format --branch`); `Err` has
/// git's reason.
pub fn check_branch_name(cli: &GitCli, name: &str, cancel: &Cancel) -> Result<(), GitError> {
    if name.trim().is_empty() || name.starts_with('-') {
        return Err(GitError::new(
            "a branch name cannot be empty or start with '-'",
        ));
    }
    cli.run_ok(
        Access::Read,
        &[
            OsStr::new("check-ref-format"),
            OsStr::new("--branch"),
            OsStr::new(name),
        ],
        None,
        READ_TIMEOUT,
        cancel,
    )
    .map(|_| ())
    .map_err(|_| {
        let mut m = String::from("'");
        m.push_str(name);
        m.push_str("' is not a valid branch name");
        GitError::new(m)
    })
}

/// Switches to local branch `name` (`git switch`), or creates a local branch tracking
/// remote-tracking branch `name` (`origin/feature` → `feature`) when `remote`. Local
/// changes that would be overwritten make git refuse, with its message.
pub fn switch(cli: &GitCli, name: &str, remote: bool, cancel: &Cancel) -> Result<(), GitError> {
    if name.starts_with('-') {
        return Err(GitError::new("not a branch name"));
    }
    let args: Vec<&OsStr> = if remote {
        vec![
            OsStr::new("switch"),
            OsStr::new("--track"),
            OsStr::new(name),
        ]
    } else {
        vec![OsStr::new("switch"), OsStr::new(name)]
    };
    cli.run_ok(Access::Write, &args, None, WRITE_TIMEOUT, cancel)?;
    Ok(())
}

/// Creates branch `name` at `HEAD`, switching to it (`git switch -c`) or not
/// (`git branch`).
pub fn create_branch(
    cli: &GitCli,
    name: &str,
    switch_to: bool,
    cancel: &Cancel,
) -> Result<(), GitError> {
    check_branch_name(cli, name, cancel)?;
    let args: Vec<&OsStr> = if switch_to {
        vec![OsStr::new("switch"), OsStr::new("-c"), OsStr::new(name)]
    } else {
        vec![OsStr::new("branch"), OsStr::new("--"), OsStr::new(name)]
    };
    cli.run_ok(Access::Write, &args, None, WRITE_TIMEOUT, cancel)?;
    Ok(())
}

/// One commit of a log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogEntry {
    /// Full id.
    pub id: String,
    /// Author name.
    pub author: String,
    /// Author time (seconds since the epoch).
    pub time: i64,
    /// Subject line.
    pub subject: String,
}

/// The last `limit` commits of `HEAD`, or of the file `path` across renames
/// (`--follow`).
pub fn log(
    cli: &GitCli,
    path: Option<&BStr>,
    limit: u32,
    cancel: &Cancel,
) -> Result<Vec<LogEntry>, GitError> {
    let n = limit.to_string();
    let p = path.map(|p| p.to_str_lossy().into_owned());
    let mut args = vec![
        OsStr::new("log"),
        OsStr::new("--no-color"),
        OsStr::new("-z"),
        OsStr::new("--format=%H%x1f%an%x1f%at%x1f%s"),
        OsStr::new("-n"),
        OsStr::new(&n),
    ];
    if let Some(p) = &p {
        args.push(OsStr::new("--follow"));
        args.push(OsStr::new("--"));
        args.push(OsStr::new(p));
    }
    let out = cli.run(Access::Read, &args, None, READ_TIMEOUT, cancel)?;
    if !out.success() {
        // A branch with no commits has no log.
        if out.stderr_text().contains("does not have any commits") {
            return Ok(Vec::new());
        }
        return Err(GitError::new(crate::cli::failure_message(&out)));
    }
    Ok(parse_log(&out.stdout))
}

/// Parses [`log`]'s output (records split by NUL, fields by 0x1f).
pub fn parse_log(out: &[u8]) -> Vec<LogEntry> {
    out.split(|&c| c == 0)
        .filter_map(|rec| {
            let rec = rec.strip_prefix(b"\n").unwrap_or(rec);
            let f: Vec<&[u8]> = rec.split(|&c| c == 0x1f).collect();
            if f.len() < 4 || f[0].len() < 40 {
                return None;
            }
            Some(LogEntry {
                id: f[0].to_str_lossy().into_owned(),
                author: f[1].to_str_lossy().into_owned(),
                time: f[2].to_str_lossy().trim().parse().unwrap_or(0),
                subject: f[3].to_str_lossy().trim_end().to_owned(),
            })
        })
        .collect()
}

/// One commit with its patch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitDetail {
    /// Full id.
    pub id: String,
    /// Parent ids.
    pub parents: Vec<String>,
    /// Author name.
    pub author: String,
    /// Author email.
    pub author_mail: String,
    /// Author time.
    pub time: i64,
    /// The whole message.
    pub message: String,
    /// The patch against the first parent (`diff --git …` sections; empty for a merge with
    /// no change against it), with renames found.
    pub patch: String,
}

const SHOW_END: &str = "\u{1e}iridis-end-of-header\u{1e}";

/// `git show` of `rev` (a commit id): header and patch.
pub fn show(cli: &GitCli, rev: &str, cancel: &Cancel) -> Result<CommitDetail, GitError> {
    if rev.starts_with('-') || rev.is_empty() {
        return Err(GitError::new("not a commit"));
    }
    let mut format = String::from("--format=%H%x00%P%x00%an%x00%ae%x00%at%x00%B");
    format.push_str(SHOW_END);
    let out = cli.run_ok(
        Access::Read,
        &[
            OsStr::new("show"),
            OsStr::new("--no-color"),
            OsStr::new("--no-ext-diff"),
            OsStr::new("--no-textconv"),
            OsStr::new("-M"),
            OsStr::new("--patch"),
            OsStr::new("-m"),
            OsStr::new("--first-parent"),
            OsStr::new(&format),
            OsStr::new(rev),
            OsStr::new("--"),
        ],
        None,
        READ_TIMEOUT,
        cancel,
    )?;
    let text = out.stdout_text();
    let Some((head, patch)) = text.split_once(SHOW_END) else {
        return Err(GitError::new("unexpected git show output"));
    };
    let f: Vec<&str> = head.splitn(6, '\0').collect();
    if f.len() < 6 {
        return Err(GitError::new("unexpected git show header"));
    }
    Ok(CommitDetail {
        id: f[0].to_owned(),
        parents: f[1].split_whitespace().map(str::to_owned).collect(),
        author: f[2].to_owned(),
        author_mail: f[3].to_owned(),
        time: f[4].trim().parse().unwrap_or(0),
        message: f[5].trim_end().to_owned(),
        patch: patch.trim_start_matches('\n').to_owned(),
    })
}

/// A remote command the terminal runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteOp {
    /// `git fetch`.
    Fetch,
    /// `git pull` (merge or rebase as the user's `pull.rebase` says).
    Pull,
    /// `git push`.
    Push,
}

/// The arguments of `op` (after the `-c` overrides [`GitCli::terminal_spec`] adds). A
/// push of a branch without an upstream sets one on the only remote, as `git push`'s own
/// hint suggests; with several remotes git's message asks which.
pub fn remote_args(op: RemoteOp, branch: Option<&str>, remotes: &[String]) -> Vec<String> {
    let s = |x: &str| x.to_owned();
    match op {
        RemoteOp::Fetch => vec![s("fetch"), s("--progress")],
        RemoteOp::Pull => vec![s("pull"), s("--progress")],
        RemoteOp::Push => match (branch, remotes) {
            (Some(b), [only]) => vec![
                s("push"),
                s("--progress"),
                s("--set-upstream"),
                only.clone(),
                b.to_owned(),
            ],
            _ => vec![s("push"), s("--progress")],
        },
    }
}

/// The repository's remotes (`git remote`).
pub fn remotes(cli: &GitCli, cancel: &Cancel) -> Result<Vec<String>, GitError> {
    let out = cli.run_ok(
        Access::Read,
        &[OsStr::new("remote")],
        None,
        READ_TIMEOUT,
        cancel,
    )?;
    Ok(out
        .stdout_text()
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branch_lines_parse() {
        let out = b"refs/heads/main\0*\0origin/main\0ahead 2, behind 1\x001798000000\0Tip\n\
refs/heads/old\0 \0origin/old\0gone\x001700000000\0Old\n\
refs/remotes/origin/HEAD\0 \0\0\x001798000000\0Tip\n\
refs/remotes/origin/main\0 \0\0\x001798000000\0Tip\n";
        let v = parse_branches(out);
        assert_eq!(v.len(), 3);
        assert!(v[0].current && v[0].ahead == 2 && v[0].behind == 1);
        assert_eq!(v[0].upstream.as_deref(), Some("origin/main"));
        assert!(v[1].gone && !v[1].current);
        assert!(v[2].remote && v[2].name == "origin/main");
    }

    #[test]
    fn log_records_parse() {
        let id = "a".repeat(40);
        let mut out = Vec::new();
        for s in ["first", "second"] {
            out.extend_from_slice(id.as_bytes());
            out.extend_from_slice(b"\x1fIridis Test\x1f1798000000\x1f");
            out.extend_from_slice(s.as_bytes());
            out.push(0);
        }
        let v = parse_log(&out);
        assert_eq!(v.len(), 2);
        assert_eq!(v[1].subject, "second");
        assert_eq!(v[0].time, 1_798_000_000);
    }

    #[test]
    fn push_sets_an_upstream_only_with_one_remote() {
        let one = vec!["origin".to_owned()];
        assert_eq!(
            remote_args(RemoteOp::Push, Some("feat"), &one),
            ["push", "--progress", "--set-upstream", "origin", "feat"]
        );
        let two = vec!["a".to_owned(), "b".to_owned()];
        assert_eq!(
            remote_args(RemoteOp::Push, Some("feat"), &two),
            ["push", "--progress"]
        );
        assert_eq!(remote_args(RemoteOp::Fetch, None, &one)[0], "fetch");
    }
}
