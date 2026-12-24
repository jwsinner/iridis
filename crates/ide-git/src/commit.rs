//! Commit and amend through the installed `git` (C-09b; ADR 0814).
//!
//! `git commit -F -` with the message on stdin (`--amend` to amend), so hooks, signing
//! (`commit.gpgsign`, `gpg.format`, `user.signingKey`), `commit.cleanup` and templates
//! behave as the user configured them; Iridis forces none of it. The command never waits
//! for a terminal (see [`crate::cli`]): a signing program that needs a passphrase prompt it
//! cannot show fails, or is stopped at the timeout or on cancel, and the failure is reported
//! as [`ErrorKind::Signing`] with git's words. In an untrusted folder hooks don't run
//! (`core.hooksPath` is an empty folder) and [`Committed::skipped_hooks`] names the ones
//! that would have.

use std::ffi::OsStr;
use std::time::Duration;

use crate::cli::{Access, COMMIT_TIMEOUT, Cancel, GitCli, Output, READ_TIMEOUT, failure_message};
use crate::repo::{ErrorKind, GitError};

/// What to commit.
#[derive(Clone, Debug)]
pub struct CommitRequest<'a> {
    /// The full message (summary line, blank line, body).
    pub message: &'a str,
    /// Replace the last commit (`--amend`).
    pub amend: bool,
    /// How long it may take (hooks, signing); [`COMMIT_TIMEOUT`] by default.
    pub timeout: Duration,
}

impl<'a> CommitRequest<'a> {
    /// A new commit with `message`.
    pub fn new(message: &'a str) -> CommitRequest<'a> {
        CommitRequest {
            message,
            amend: false,
            timeout: COMMIT_TIMEOUT,
        }
    }
}

/// A commit that was made.
#[derive(Clone, Debug)]
pub struct Committed {
    /// Its full object id.
    pub id: String,
    /// The first line of its message.
    pub summary: String,
    /// Hooks that exist but did not run (untrusted folder), by name.
    pub skipped_hooks: Vec<String>,
    /// What git and the hooks printed (stdout, then stderr).
    pub output: String,
}

/// Commits the staged changes (or amends `HEAD`).
pub fn commit(
    cli: &GitCli,
    req: &CommitRequest<'_>,
    cancel: &Cancel,
) -> Result<Committed, GitError> {
    if req.message.trim().is_empty() {
        return Err(GitError::new("the commit message is empty"));
    }
    let cli = cli.prepare(cancel)?;
    let skipped_hooks = if cli.trusted() {
        Vec::new()
    } else {
        cli.hooks_present(cancel)
    };
    let mut args = vec![OsStr::new("commit"), OsStr::new("-F"), OsStr::new("-")];
    if req.amend {
        args.push(OsStr::new("--amend"));
    }
    let out = cli.run(
        Access::Write,
        &args,
        Some(req.message.as_bytes()),
        req.timeout,
        cancel,
    );
    let out = match out {
        Ok(o) => o,
        Err(e) if e.kind() == ErrorKind::TimedOut => {
            let mut m = String::from(e.message());
            m.push_str(
                ". If git was waiting for a signing passphrase, use a graphical pinentry or \
                 an agent: Iridis runs git without a terminal.",
            );
            return Err(GitError::with_kind(ErrorKind::TimedOut, m));
        }
        Err(e) => return Err(e),
    };
    if !out.success() {
        let e = classify(&out);
        if e.kind() == ErrorKind::Other
            && let Some(lock) = cli.index_lock()
        {
            return Err(lock.error(e.message()));
        }
        return Err(e);
    }
    let head = cli.run_ok(
        Access::Read,
        &[OsStr::new("rev-parse"), OsStr::new("HEAD")],
        None,
        READ_TIMEOUT,
        cancel,
    )?;
    let mut output = out.stdout_text();
    let err = out.stderr_text();
    if !err.trim().is_empty() {
        if !output.is_empty() && !output.ends_with('\n') {
            output.push('\n');
        }
        output.push_str(&err);
    }
    Ok(Committed {
        id: head.stdout_text().trim().to_owned(),
        summary: req.message.lines().next().unwrap_or("").trim().to_owned(),
        skipped_hooks,
        output,
    })
}

/// Words that only a signing failure prints (git's and the signing programs'; they stay
/// English in every translation of git's own message: the program names).
const SIGNING: &[&str] = &[
    "gpg failed to sign",
    "gpg: signing failed",
    "failed to sign the data",
    "gpg:",
    "gpgsm:",
    "ssh-keygen",
    "pinentry",
    "signing failed",
    "no secret key",
    "inappropriate ioctl for device",
];

/// What a failed `git commit` means.
pub fn classify(out: &Output) -> GitError {
    let all = {
        let mut s = out.stdout_text();
        s.push('\n');
        s.push_str(&out.stderr_text());
        s
    };
    let lower = all.to_ascii_lowercase();
    if SIGNING.iter().any(|w| lower.contains(w)) {
        let mut m = String::from("Signing the commit failed. ");
        m.push_str(failure_message(out).trim());
        m.push_str(
            "\nIridis runs git without a terminal, so a passphrase prompt must come from a \
             graphical pinentry or an agent (gpg-agent, ssh-agent). Nothing was committed.",
        );
        return GitError::with_kind(ErrorKind::Signing, m);
    }
    // LC_ALL is the user's for commits; these phrases are git's English, the common case.
    if lower.contains("nothing to commit")
        || lower.contains("no changes added to commit")
        || lower.contains("nothing added to commit")
    {
        return GitError::with_kind(
            ErrorKind::NothingToCommit,
            "Nothing is staged. Stage changes first, or use Amend to change the last commit's \
             message.",
        );
    }
    GitError::new(failure_message(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn out(stdout: &str, stderr: &str) -> Output {
        Output {
            code: Some(1),
            stdout: stdout.as_bytes().to_vec(),
            stderr: stderr.as_bytes().to_vec(),
        }
    }

    #[test]
    fn failures_are_classified() {
        let e = classify(&out(
            "",
            "error: gpg failed to sign the data\nfatal: failed to write commit object\n",
        ));
        assert_eq!(e.kind(), ErrorKind::Signing);
        assert!(e.message().contains("gpg failed to sign"));
        let e = classify(&out(
            "",
            "error: Load key \"/k\": incorrect passphrase supplied to decrypt private key?\nfatal: failed to write commit object\n(ssh-keygen)",
        ));
        assert_eq!(e.kind(), ErrorKind::Signing);
        let e = classify(&out(
            "On branch main\nnothing to commit, working tree clean\n",
            "",
        ));
        assert_eq!(e.kind(), ErrorKind::NothingToCommit);
        let e = classify(&out("", "pre-commit: tests failed\n"));
        assert_eq!(e.kind(), ErrorKind::Other);
        assert_eq!(e.message(), "pre-commit: tests failed");
    }
}
