//! Reloading a file that changed on disk as one undoable edit (ZED-01, JB-21; ADR 1110).
//!
//! `mix format` in the terminal, `git checkout` or `git stash`, an AI agent or a generator
//! rewrites an open file. The editor used to take the new text whole (`set_value`), which put
//! the cursor at the top and dropped the undo history. Now the new text is diffed against
//! the buffer off the UI thread (`ide_doc::Reformat`, the formatter's line diff), and the
//! difference is applied to the editor as one edit:
//!
//! - every view's cursors, selections and first visible line move with the code they were
//!   on, in the owner view and in the other groups' views of the file;
//! - Undo returns to the text the buffer had before the reload (then the buffer is dirty:
//!   it differs from the file), and Redo applies the reload again (clean once typing pauses).
//!
//! Files over [`DIFF_LIMIT`] (old and new text together) are not diffed: they are replaced
//! whole as before, keeping each view's cursor and scroll but not the undo history.

use std::path::Path;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use ide_doc::{LoadedFile, Reformat, Rope, Version};

/// Disk checks and rereads started and not yet landed, over all tabs; the most at once; and
/// how many were started (ADR 1240). Each holds the file's bytes, a copy of the buffer and a
/// plan until it lands. The journey probe shows them.
static IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
static STARTED: AtomicU64 = AtomicU64::new(0);

/// One disk check or reread on its way: counted in [`in_flight`] until dropped (when its
/// result has been dealt with, or its task is dropped).
pub(super) struct InFlight(());

impl InFlight {
    pub(super) fn start() -> Self {
        let now = IN_FLIGHT.fetch_add(1, Ordering::Relaxed) + 1;
        PEAK.fetch_max(now, Ordering::Relaxed);
        STARTED.fetch_add(1, Ordering::Relaxed);
        InFlight(())
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        IN_FLIGHT.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Disk checks and rereads in flight now, the most at once so far, and how many started.
pub fn in_flight() -> (usize, usize, u64) {
    (
        IN_FLIGHT.load(Ordering::Relaxed),
        PEAK.load(Ordering::Relaxed),
        STARTED.load(Ordering::Relaxed),
    )
}

/// Above this many bytes of old and new text together, a reload replaces the text whole
/// instead of diffing (the diff and the undo entry's copy of both texts grow with the file).
/// 32 MiB: a 16 MiB file, about 600,000 lines of code, still reloads as an edit.
pub(super) const DIFF_LIMIT: usize = 32 << 20;

/// What applying a reread does to the buffer.
pub(super) enum Plan {
    /// The buffer already holds the file's text.
    Same,
    /// One edit takes the buffer (its text was `old`) to the file's text.
    Edit {
        /// The buffer's text the edit was planned from.
        old: String,
        /// The edit.
        plan: Reformat,
    },
    /// Too large to diff: replace the whole text.
    Whole,
}

/// A file read again, with what to do to the buffer.
pub(super) struct Reread {
    /// The file as read.
    pub file: LoadedFile,
    /// The document version the plan was made from: applied only at that version.
    pub base: Version,
    /// The plan.
    pub plan: Plan,
}

/// Reads `path` and plans the edit from the buffer's text `rope` (the document at `base`).
/// Blocking: run it off the UI thread.
pub(super) fn reread(path: &Path, base: Version, rope: Rope) -> std::io::Result<Reread> {
    let file = LoadedFile::read(path)?;
    journey_gate();
    Ok(plan(file, base, &rope))
}

/// Journeys only (the driver build): while the file named by `IRIDIS_JOURNEY_RELOAD_GATE`
/// exists, a reread that has read the file waits (at most 30 s) before it is planned and
/// applied, and says so with `<gate>.held`, so a journey can type, or type and save, while
/// a reload reads (`reload-keeps-undo` steps 7 and 9, ADRs 1187 and 1204).
#[cfg(feature = "driver")]
fn journey_gate() {
    slow_read();
    let Some(gate) = std::env::var_os("IRIDIS_JOURNEY_RELOAD_GATE") else {
        return;
    };
    let gate = Path::new(&gate);
    if !gate.exists() {
        return;
    }
    let mut held = gate.as_os_str().to_owned();
    held.push(".held");
    let _ = std::fs::write(&held, "");
    let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while gate.exists() && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let _ = std::fs::remove_file(&held);
}

/// Journeys only: while the file named by `IRIDIS_JOURNEY_SLOW_READ` exists, a reread takes
/// 400 ms longer, as reading and planning a multi-megabyte file does (`reload-keeps-undo`
/// step 10, ADR 1240).
#[cfg(feature = "driver")]
fn slow_read() {
    if std::env::var_os("IRIDIS_JOURNEY_SLOW_READ").is_some_and(|p| Path::new(&p).exists()) {
        std::thread::sleep(std::time::Duration::from_millis(400));
    }
}

#[cfg(not(feature = "driver"))]
#[inline]
fn journey_gate() {}

/// Plans the edit taking `rope` (the document at `base`) to `file`'s text. Pure; off the
/// UI thread (a 10,000-line file with one changed line: well under a millisecond, see ADR
/// 1110).
pub(super) fn plan(file: LoadedFile, base: Version, rope: &Rope) -> Reread {
    let new = file.text();
    let plan = if rope.len() + new.len() > DIFF_LIMIT {
        Plan::Whole
    } else if rope.len() == new.len() && *rope == new {
        Plan::Same
    } else {
        let old = rope.to_string();
        match Reformat::plan(&old, new, None) {
            Some(plan) => Plan::Edit { old, plan },
            None => Plan::Same,
        }
    };
    Reread { file, base, plan }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ide_doc::DocStore;

    fn lines(n: usize, f: impl Fn(usize) -> String) -> String {
        (0..n).map(|i| f(i) + "\n").collect()
    }

    fn file(text: &str) -> LoadedFile {
        LoadedFile::untitled(text)
    }

    fn version() -> Version {
        let mut s = DocStore::new();
        let id = s.create("");
        s.get(id).unwrap().version()
    }

    /// The edit an external rewrite of line 10 of 80 becomes: only that line, and a cursor
    /// on line 40 stays on line 40 (the same column).
    #[test]
    fn a_reload_is_one_small_edit_and_cursors_keep_their_line() {
        let old = lines(80, |i| format!("  line_{i} = {i}"));
        let new = old.replace("  line_10 = 10\n", "  line_10 = :changed\n");
        let r = plan(file(&new), version(), &Rope::from_str(&old));
        let Plan::Edit { old: o, plan } = &r.plan else {
            panic!("not an edit")
        };
        assert_eq!(o, &old);
        assert_eq!(plan.apply(&old), new);
        assert_eq!(plan.hunks(), 1);
        let line10 = old.find("  line_10").unwrap();
        assert!(plan.range().start >= line10 && plan.range().end <= line10 + 15);
        let at = old.find("  line_40 = 40").unwrap() + 4;
        let moved = plan.map(&old, at);
        let line_of = |t: &str, o: usize| t[..o].matches('\n').count();
        assert_eq!(line_of(&new, moved), 40);
        assert_eq!(&new[moved..moved + 5], &old[at..at + 5]);
    }

    /// Lines added above the cursor push it down by as many lines; removed ones pull it up.
    #[test]
    fn lines_added_or_removed_above_move_the_cursor_with_its_code() {
        let old = lines(80, |i| format!("x{i}"));
        let mut new = String::from("# a\n# b\n# c\n");
        new.push_str(&old.replace("x60\nx61\n", ""));
        let r = plan(file(&new), version(), &Rope::from_str(&old));
        let Plan::Edit { plan, .. } = &r.plan else {
            panic!("not an edit")
        };
        assert_eq!(plan.hunks(), 2);
        let at = old.find("x40\n").unwrap();
        let moved = plan.map(&old, at);
        assert_eq!(&new[moved..moved + 4], "x40\n");
        assert_eq!(new[..moved].matches('\n').count(), 43);
        let at = old.find("x70\n").unwrap();
        assert_eq!(&new[plan.map(&old, at)..][..4], "x70\n");
    }

    #[test]
    fn the_same_text_is_no_edit_and_huge_files_are_replaced_whole() {
        let old = "a\r\nb\r\n";
        assert!(matches!(
            plan(file(old), version(), &Rope::from_str(old)).plan,
            Plan::Same
        ));
        let big = "x".repeat(DIFF_LIMIT);
        assert!(matches!(
            plan(file(&big), version(), &Rope::from_str("y")).plan,
            Plan::Whole
        ));
    }

    /// A rewrite that changes only line endings (an editor on Windows saving the file) is
    /// still one edit, and applying it gives exactly the file's bytes.
    #[test]
    fn a_line_ending_rewrite_applies_exactly() {
        let old = lines(50, |i| format!("l{i}"));
        let new = old.replace('\n', "\r\n");
        let r = plan(file(&new), version(), &Rope::from_str(&old));
        let Plan::Edit { plan, .. } = &r.plan else {
            panic!("not an edit")
        };
        assert_eq!(plan.apply(&old), new);
    }

    /// The cost on the UI thread's behalf (it runs on a background thread): a 10,000-line
    /// file with one changed line, and with every line changed (a checkout of another
    /// version). Printed for ADR 1110; bounded loosely so a loaded machine still passes.
    #[test]
    #[allow(clippy::disallowed_macros)] // HOT-OK: a test's measurement
    fn planning_a_10k_line_reload_is_cheap() {
        let old = lines(10_000, |i| {
            format!("  def f{i}(x), do: x + {i} # some padding to look like code")
        });
        let one = old.replace("def f5000(x)", "def f5000(y)");
        let all = lines(10_000, |i| format!("  def g{i}(x), do: x * {i}"));
        let rope = Rope::from_str(&old);
        for (name, new) in [("one line", &one), ("every line", &all)] {
            let t = std::time::Instant::now();
            let r = plan(file(new), version(), &rope);
            let took = t.elapsed();
            let Plan::Edit { plan, old: o } = &r.plan else {
                panic!("{name}: not an edit")
            };
            assert_eq!(plan.apply(o), *new);
            eprintln!("reload plan, 10k lines, {name}: {took:?}");
            assert!(took.as_secs() < 5, "{name}: {took:?}");
        }
    }
}
