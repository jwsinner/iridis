//! Temporary files a crashed or killed Iridis left behind (JB-17, ADR 1151).
//!
//! Every writer of user files names its temporary sibling `.<name>.<tag>-<pid>-<seq>`
//! (ADR 1070; a name too long for that is cut to `<prefix>~<hash>`, ADR 1184), and older
//! builds `.<name>.iridis-save-<pid>`. A crash between creating it
//! and renaming it leaves it in the project, where it shows in Files, in `git status` and in
//! searches. A file is Iridis's own only when all of these hold:
//!
//! - its name has that exact form, with a tag of [`TAGS`] and decimal pid and sequence;
//! - it is a regular file (not a link, not a folder);
//! - it was last changed at least [`MIN_AGE`] ago, so no save is still writing it;
//! - the process named by the pid is not running (Unix). Windows, where the pid is not
//!   checked, waits [`MIN_AGE_NO_PID`] instead.
//!
//! What happens to it: a copy whose bytes equal the file it was for holds nothing new and
//! is removed. Any other (a save cut short, or the full copy kept after an in-place write
//! failed, which may be the only whole copy of the text) goes to the trash, where the user
//! can still get it back. Nothing else is ever touched.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::Trash;

/// The writers' tags (`ide_write::Options::new`), each Iridis's own.
pub const TAGS: &[&str] = &[
    "iridis-save",
    "iridis-replace",
    "iridis-hex",
    "iridis-gen",
    "iridis-git",
    "iridis-profile",
    "iridis-runs",
    "iridis-settings",
    "iridis-import",
    "iridis-session",
    "iridis-pins",
];

/// How old a temporary file must be (last change) before it is swept.
pub const MIN_AGE: Duration = Duration::from_secs(10 * 60);

/// The same where the writer's pid can't be checked (Windows).
pub const MIN_AGE_NO_PID: Duration = Duration::from_secs(24 * 60 * 60);

/// A temporary file name taken apart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TempName {
    /// The name of the file it was written for.
    pub target: String,
    /// The writer's tag.
    pub tag: &'static str,
    /// The writing process.
    pub pid: u32,
}

/// `.<target>.<tag>-<pid>-<seq>` or `.<target>.<tag>-<pid>` (older builds); `None` for
/// anything else.
pub fn parse(name: &OsStr) -> Option<TempName> {
    let name = name.to_str()?;
    let rest = name.strip_prefix('.')?;
    let digits = |s: &str| !s.is_empty() && s.len() <= 20 && s.bytes().all(|b| b.is_ascii_digit());
    for &tag in TAGS {
        let marker_len = tag.len() + 2; // ".<tag>-"
        let Some(at) = rest.rmatch_indices(tag).map(|(i, _)| i).find(|&i| {
            i > 0
                && rest.as_bytes()[i - 1] == b'.'
                && rest.as_bytes().get(i + tag.len()) == Some(&b'-')
        }) else {
            continue;
        };
        let at = at - 1;
        let target = &rest[..at];
        let tail = &rest[at + marker_len..];
        let (pid, seq) = match tail.split_once('-') {
            Some((p, s)) => (p, Some(s)),
            None => (tail, None),
        };
        if target.is_empty() || !digits(pid) || seq.is_some_and(|s| !digits(s)) {
            continue;
        }
        return Some(TempName {
            target: target.to_owned(),
            tag,
            pid: pid.parse().ok()?,
        });
    }
    None
}

/// What the sweep did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Swept {
    /// Removed: copies identical to their file.
    pub removed: Vec<PathBuf>,
    /// Moved to the trash: copies that differ from their file, or whose file is gone.
    pub trashed: Vec<PathBuf>,
    /// Left in place: the trash refused them.
    pub kept: Vec<PathBuf>,
}

impl Swept {
    /// Whether nothing was found.
    pub fn is_empty(&self) -> bool {
        self.removed.is_empty() && self.trashed.is_empty() && self.kept.is_empty()
    }
}

/// Whether the process `pid` may still be running (Unix: a signal-0 probe; `true` when
/// unknown, so a file is kept).
fn alive(pid: u32) -> bool {
    if pid == std::process::id() {
        return true;
    }
    #[cfg(unix)]
    {
        use rustix::process::{Pid, test_kill_process};
        match i32::try_from(pid).ok().and_then(Pid::from_raw) {
            Some(p) => !matches!(test_kill_process(p), Err(rustix::io::Errno::SRCH)),
            None => true,
        }
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Whether `path` is a stale temporary file of Iridis's (see the module docs), at `now`.
pub fn is_stale(path: &Path, now: SystemTime) -> Option<TempName> {
    let t = parse(path.file_name()?)?;
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() {
        return None;
    }
    let age = now
        .duration_since(meta.modified().ok()?)
        .unwrap_or_default();
    let ok = if cfg!(unix) {
        age >= MIN_AGE && !alive(t.pid)
    } else {
        age >= MIN_AGE_NO_PID
    };
    ok.then_some(t)
}

/// Sweeps the stale temporary files among `candidates` (paths whose names look like
/// one; the rest is ignored): identical copies are removed, others go to `trash`.
pub fn sweep(candidates: &[PathBuf], trash: &Trash, now: SystemTime) -> Swept {
    let mut out = Swept::default();
    for p in candidates {
        let Some(t) = is_stale(p, now) else { continue };
        let target = target_of(p, &t.target);
        let same = match (fs::read(p), fs::read(&target)) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        };
        if same {
            if fs::remove_file(p).is_ok() {
                out.removed.push(p.clone());
            }
        } else {
            match trash.put(p) {
                Ok(_) => out.trashed.push(p.clone()),
                Err(_) => out.kept.push(p.clone()),
            }
        }
    }
    out
}

/// The file a temporary copy at `temp` was written for: `part` is its name, or the
/// shortened form a long name gets (`<prefix>~<hash>`, ADR 1184), matched against the
/// folder's files. A missing file yields the plain name (the copy then goes to the trash).
fn target_of(temp: &Path, part: &str) -> PathBuf {
    let plain = temp.with_file_name(part);
    if plain.exists() || !part.contains('~') {
        return plain;
    }
    let found = temp
        .parent()
        .and_then(|dir| fs::read_dir(dir).ok())
        .and_then(|rd| {
            rd.flatten()
                .map(|e| e.file_name())
                .find(|n| n.len() > part.len() && ide_write::temp_part_is_for(part, n))
        });
    match found {
        Some(n) => temp.with_file_name(n),
        None => plain,
    }
}

/// The candidates in one folder (not recursive): for Iridis's own state folders.
pub fn in_folder(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    rd.flatten()
        .filter(|e| parse(&e.file_name()).is_some())
        .map(|e| e.path())
        .collect()
}

/// The candidates in a walked tree (files whose name looks like one).
pub fn in_tree(tree: &crate::ProjectTree) -> Vec<PathBuf> {
    tree.iter()
        .filter(|(i, e)| {
            !e.is_dir && {
                let n = tree.name(*i);
                n.starts_with('.') && n.contains(".iridis-")
            }
        })
        .filter(|(i, _)| parse(OsStr::new(tree.name(*i))).is_some())
        .map(|(i, _)| tree.path(i))
        .collect()
}

#[cfg(test)]
#[allow(clippy::disallowed_macros)] // HOT-OK: tests only
mod tests {
    use super::*;
    #[cfg(target_os = "linux")]
    use crate::testutil::TempDir;

    #[test]
    fn only_iridis_names_parse() {
        let p = |s: &str| parse(OsStr::new(s));
        assert_eq!(
            p(".money.ex.iridis-save-4242-7"),
            Some(TempName {
                target: "money.ex".into(),
                tag: "iridis-save",
                pid: 4242
            })
        );
        assert_eq!(p(".a.b.ex.iridis-gen-1-0").unwrap().target, "a.b.ex");
        assert_eq!(p(".x.iridis-save-99").unwrap().pid, 99); // older builds
        for not in [
            "money.ex",
            "money.ex.iridis-save-1-2",  // no leading dot
            ".money.ex.iridis-save-",    // no pid
            ".money.ex.iridis-save-1-x", // not a number
            ".money.ex.iridis-saver-1-2",
            ".money.ex.vim-save-1-2",
            "..iridis-save-1-2", // no target
            ".money.ex.swp",
        ] {
            assert_eq!(p(not), None, "{not}");
        }
    }

    /// Hardening Q (finding 5): a file whose name is near the limit gets a shortened
    /// temporary name (`.<prefix>~<hash>.<tag>-<pid>-<seq>`). The sweep still knows it as
    /// Iridis's and finds the file it was for: an identical copy is removed (on main it went
    /// to the trash, its file never found), a different one is trashed, and a user's file
    /// with a `~` in its name is left alone.
    #[cfg(target_os = "linux")] // `Trash::at`
    #[test]
    fn shortened_copies_of_long_names_are_matched_to_their_file() {
        let d = TempDir::new();
        let proj = d.path().join("proj");
        fs::create_dir_all(&proj).unwrap();
        let trash = Trash::at(d.path().join("trash"));
        let dead = dead_pid();
        let long = format!("{}.ex", "l".repeat(240));
        let file = proj.join(&long);
        fs::write(&file, "same\n").unwrap();
        let other = format!("{}.ex", "m".repeat(240));
        fs::write(proj.join(&other), "mine\n").unwrap();
        let temp_for = |name: &str, seq: u32| {
            let t = ide_write::temp_path(&proj.join(name), "iridis-save");
            let n = t.file_name().unwrap().to_str().unwrap().to_owned();
            let at = n.find(".iridis-save-").unwrap();
            proj.join(format!("{}.iridis-save-{dead}-{seq}", &n[..at]))
        };
        let same = temp_for(&long, 0);
        assert!(same.file_name().unwrap().len() <= ide_write::NAME_MAX);
        assert!(same.to_string_lossy().contains('~'), "{same:?}");
        fs::write(&same, "same\n").unwrap();
        let differs = temp_for(&long, 1);
        fs::write(&differs, "cut sho").unwrap();
        let user = proj.join("notes~0123456789abcdef.txt");
        fs::write(&user, "mine").unwrap();
        let later = SystemTime::now() + MIN_AGE + Duration::from_secs(1);
        let got = sweep(
            &[same.clone(), differs.clone(), user.clone()],
            &trash,
            later,
        );
        assert_eq!(got.removed, std::slice::from_ref(&same));
        assert_eq!(got.trashed, std::slice::from_ref(&differs));
        assert_eq!(fs::read_to_string(&file).unwrap(), "same\n");
        assert_eq!(fs::read_to_string(proj.join(&other)).unwrap(), "mine\n");
        assert!(user.exists());
    }

    /// A process that ran and is gone, for the pid in the names.
    #[cfg(target_os = "linux")]
    fn dead_pid() -> u32 {
        let mut c = std::process::Command::new("true").spawn().unwrap();
        let pid = c.id();
        c.wait().unwrap();
        pid
    }

    /// Main swept nothing: a save killed mid-write left `.money.ex.iridis-save-<pid>-<n>`
    /// in the project for good. Now an identical copy is removed, a different one goes to
    /// the trash, and a young one, a live writer's, a lookalike, a link and a folder are
    /// left alone.
    #[cfg(target_os = "linux")] // `Trash::at`
    #[test]
    fn stale_copies_go_and_everything_else_stays() {
        let d = TempDir::new();
        let proj = d.path().join("proj");
        fs::create_dir_all(proj.join("lib")).unwrap();
        let trash = Trash::at(d.path().join("trash"));
        let dead = dead_pid();
        let money = proj.join("lib/money.ex");
        fs::write(&money, "defmodule Money do end\n").unwrap();
        let mk = |name: &str, body: &str| {
            let p = proj.join("lib").join(name);
            fs::write(&p, body).unwrap();
            p
        };
        let same = mk(
            &format!(".money.ex.iridis-save-{dead}-0"),
            "defmodule Money do end\n",
        );
        let differs = mk(
            &format!(".money.ex.iridis-save-{dead}-1"),
            "defmodule Money do\n",
        );
        let orphan = mk(&format!(".gone.ex.iridis-replace-{dead}-0"), "only copy\n");
        let live = mk(
            &format!(".money.ex.iridis-save-{}-2", std::process::id()),
            "x",
        );
        let lookalike = mk(&format!(".money.ex.vim-save-{dead}-0"), "x");
        let user = mk("notes.iridis-save-1-2.txt", "mine");
        let link = proj.join("lib").join(format!(".l.ex.iridis-save-{dead}-3"));
        std::os::unix::fs::symlink(&money, &link).unwrap();
        let folder = proj.join("lib").join(format!(".f.iridis-save-{dead}-4"));
        fs::create_dir(&folder).unwrap();
        let all = vec![
            same.clone(),
            differs.clone(),
            orphan.clone(),
            live.clone(),
            lookalike.clone(),
            user.clone(),
            link.clone(),
            folder.clone(),
        ];
        // Too young: nothing yet.
        let now = SystemTime::now();
        assert!(sweep(&all, &trash, now).is_empty());
        // Old enough.
        let later = now + MIN_AGE + Duration::from_secs(1);
        let got = sweep(&all, &trash, later);
        assert_eq!(got.removed, std::slice::from_ref(&same));
        assert_eq!(got.trashed, [differs.clone(), orphan.clone()]);
        assert!(got.kept.is_empty());
        for gone in [&same, &differs, &orphan] {
            assert!(!gone.exists(), "{}", gone.display());
        }
        for stays in [&live, &lookalike, &user, &link, &folder, &money] {
            assert!(fs::symlink_metadata(stays).is_ok(), "{}", stays.display());
        }
        assert_eq!(
            fs::read_to_string(&money).unwrap(),
            "defmodule Money do end\n"
        );
        // The trashed copies can be had back.
        let in_trash: Vec<_> = fs::read_dir(d.path().join("trash/files"))
            .unwrap()
            .flatten()
            .map(|e| fs::read_to_string(e.path()).unwrap())
            .collect();
        assert!(in_trash.contains(&"only copy\n".to_owned()), "{in_trash:?}");
        // The tree finds the candidates by name.
        let tree = crate::walk(&proj, &crate::WalkOptions::default()).unwrap();
        let mut found = in_tree(&tree);
        found.sort();
        let mut want = vec![live.clone(), link.clone()];
        want.sort();
        assert_eq!(found, want);
    }
}
