//! The text model's journeys (hardening batch K1; ADRs 1110–1115).
//!
//! - `reload-keeps-undo` (ZED-01, JB-21, ZED-44, ZED-26): a clean `money.ex` rewritten
//!   by another program (three header lines and a changed line above the cursor) reloads
//!   as one edit: the cursor stays on its code, Ctrl/Cmd+Z brings the old text back
//!   (dirty: it is not what is on disk), redo puts the disk's text back (clean again, by
//!   content). Typing and undoing is clean. Then, with unsaved text, a `touch` and a
//!   rewrite with the same bytes through a rename (a `git checkout` of the same content)
//!   show no banner and keep the text. Last (hardening Q, ADR 1187): Reload on the banner,
//!   keys typed while the file is read: kept, and the banner asks again.
//! - `crlf-line-endings` (VSC-13, JB-14, ZED-10, VIM-05): a CRLF `money.ex`; Enter, a
//!   paste of lines copied from an LF file, and Vim's `o`, `O`, `A`, `J` and `yyp`; after
//!   the save the file has no bare LF and each change is in it. Non-ASCII text (accents,
//!   an emoji, CJK, a flag) typed with Vim off and on, with Enter between two of its
//!   characters (hardening R, ADR 1190). `o` then `k.` opens a second line with the same
//!   text, and Backspace past where an insert began then `.` on a copy of the line deletes
//!   the character before the cursor again (hardening U, ADRs 1221, 1222).

use std::path::Path;
use std::time::{Duration, SystemTime};

use serde_json::Value;

use super::Env;
use super::alpha::{drive, type_q, vim_cmd, vim_keys, wait_vim};
use super::app::{App, active_text};
use super::flows::{go_to_file, go_to_text, project_copy, s, save, wait_open};
use crate::util::Res;

const MIN: Duration = Duration::from_secs(60);

/// The editor's Redo (gpui-base's binding: Ctrl+Y off macOS).
const REDO: &str = if cfg!(target_os = "macos") {
    "cmd-shift-z"
} else {
    "ctrl-y"
};

fn read(p: &Path) -> Res<String> {
    std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))
}

fn cursor_line(st: &Value) -> Option<u64> {
    st["active"]["cursor_line"].as_u64()
}

fn clean(st: &Value) -> bool {
    st["active"]["dirty"] == Value::Bool(false)
}

/// Writes `text` as `git checkout` does: a new file renamed over the old one.
fn write_by_rename(p: &Path, text: &str) -> Res<()> {
    let tmp = p.with_extension("ex.k1tmp");
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, p).map_err(|e| e.to_string())
}

/// Lets the watcher and the disk check see a change, then takes a fresh snapshot.
fn settle(a: &mut App) -> Res<Value> {
    std::thread::sleep(Duration::from_millis(1500));
    a.frames(3)?;
    a.state().ok_or_else(|| "no probe state".to_owned())
}

/// `reload-keeps-undo`.
pub fn reload_keeps_undo(
    env: &mut Env,
    steps: &mut Vec<String>,
    notes: &mut Vec<String>,
) -> Res<()> {
    let project = project_copy(env, "reload-keeps-undo", "library")?;
    let money = project.join("lib/sample_bank/money.ex");
    let saved = read(&money)?;
    let mut spec = env.spec("reload-keeps-undo", vec![s(&project), s(&money)], &project);
    spec.env.push(("IRIDIS_TRUST_FOR_PERF".into(), "1".into()));
    // Step 7: a reread waits while this file exists (driver builds only).
    let gate = spec.dir.join("reload-gate");
    spec.env
        .push(("IRIDIS_JOURNEY_RELOAD_GATE".into(), s(&gate)));
    drive(env, &spec, 0, steps, notes, |a, notes| {
        wait_open(a, &project)?;
        a.wait_state("the editor has focus", MIN, |st| st["focus"] == "editor")?;
        let line = go_to_text(a, "def subtract(%__MODULE__{cents: cents} = money, amount)")?;
        let at = u64::from(line) + 1;
        a.wait_state("the cursor on subtract", MIN, move |st| {
            cursor_line(st) == Some(at)
        })?;

        // 1. Another program rewrites the clean file.
        a.step("external rewrite: 3 header lines, line 3 changed");
        let theirs = format!(
            "# header 1\n# header 2\n# header 3\n{}",
            saved.replacen("Integer cents", "Whole cents", 1)
        );
        std::fs::write(&money, &theirs).map_err(|e| e.to_string())?;
        let want = theirs.clone();
        let st = a.wait_state("reloaded, the cursor still on subtract", MIN, move |st| {
            active_text(st) == want && clean(st) && st["active"]["conflict"] == Value::Bool(false)
        })?;
        notes.push(format!(
            "after the reload: cursor line {:?} (was {at})",
            cursor_line(&st)
        ));
        if cursor_line(&st) != Some(at + 3) {
            return Err(format!(
                "the reload moved the cursor: line {:?}, want {}",
                cursor_line(&st),
                at + 3
            ));
        }

        // 2. Undo brings the text before the reload back; it is not the disk's: dirty.
        a.step("Ctrl/Cmd+Z after the reload");
        a.key("secondary-z")?;
        let want = saved.clone();
        a.wait_state("undo restored the old text, dirty", MIN, move |st| {
            active_text(st) == want && st["active"]["dirty"] == Value::Bool(true)
        })?;

        // 3. Redo: the disk's text again, and clean (by content, ZED-44).
        a.step("redo");
        a.key(REDO)?;
        let want = theirs.clone();
        a.wait_state("redo re-applied the reload, clean", MIN, move |st| {
            active_text(st) == want && clean(st)
        })?;

        // 4. Typing then undoing it is clean again (ZED-44).
        a.key("end")?;
        type_q(a, " # z")?;
        a.wait_state("typed, dirty", MIN, |st| {
            active_text(st).contains(" # z") && st["active"]["dirty"] == Value::Bool(true)
        })?;
        a.key("secondary-z")?;
        let want = theirs.clone();
        a.wait_state("undone, clean", MIN, move |st| {
            active_text(st) == want && clean(st)
        })?;

        // 5. ZED-26: with unsaved text, a touch is no change on disk.
        type_q(a, " # mine")?;
        a.wait_state("unsaved text", MIN, |st| {
            active_text(st).contains(" # mine") && st["active"]["dirty"] == Value::Bool(true)
        })?;
        a.step("touch money.ex");
        std::fs::File::options()
            .write(true)
            .open(&money)
            .and_then(|f| f.set_modified(SystemTime::now() + Duration::from_secs(5)))
            .map_err(|e| e.to_string())?;
        let st = settle(a)?;
        if st["active"]["conflict"] != Value::Bool(false) || !active_text(&st).contains(" # mine") {
            return Err(format!(
                "a touch read as a change: conflict {} notice {:?}",
                st["active"]["conflict"], st["status"]["notice"]
            ));
        }

        // 6. The same bytes written through a rename (a checkout of identical content).
        a.step("rewrite money.ex with the same bytes, by rename");
        write_by_rename(&money, &theirs)?;
        let st = settle(a)?;
        if st["active"]["conflict"] != Value::Bool(false)
            || !active_text(&st).contains(" # mine")
            || st["active"]["dirty"] != Value::Bool(true)
        {
            return Err(format!(
                "an identical rewrite read as a change: conflict {} dirty {} notice {:?}",
                st["active"]["conflict"], st["active"]["dirty"], st["status"]["notice"]
            ));
        }
        if read(&money)? != theirs {
            return Err("the file changed under the journey".into());
        }

        // 7. Hardening Q (finding 8, ADR 1187): another program changes the file under the
        // unsaved text; Reload on the banner; keys typed while the file is read are kept,
        // and the banner asks again. On main the reload replaced the whole text.
        a.step("external change under unsaved text");
        let third = format!("# third\n{theirs}");
        std::fs::write(&money, &third).map_err(|e| e.to_string())?;
        a.wait_state("the changed-on-disk banner", MIN, |st| {
            st["active"]["conflict"] == Value::Bool(true)
        })?;
        std::fs::write(&gate, "").map_err(|e| e.to_string())?;
        a.step("Reload, then type while it reads");
        a.click_id("conflict-reload")?;
        a.wait_state("the banner answered", MIN, |st| {
            st["active"]["conflict"] == Value::Bool(false)
        })?;
        type_q(a, " # during")?;
        a.wait_state("typed during the read", MIN, |st| {
            active_text(st).contains(" # during")
        })?;
        let _ = std::fs::remove_file(&gate);
        let st = settle(a)?;
        if !active_text(&st).contains(" # during") || !active_text(&st).contains(" # mine") {
            return Err(format!(
                "the reload threw away text typed while it read: dirty {} notice {:?}",
                st["active"]["dirty"], st["status"]["notice"]
            ));
        }
        if st["active"]["conflict"] != Value::Bool(true)
            || st["active"]["dirty"] != Value::Bool(true)
        {
            return Err(format!(
                "the typed text kept, but not asked about: conflict {} dirty {}",
                st["active"]["conflict"], st["active"]["dirty"]
            ));
        }
        notes.push(
            "keys typed while a reload read the file: kept, and the banner asks again".into(),
        );
        // Reload again (nothing typed this time): the disk's text, clean.
        a.click_id("conflict-reload")?;
        let want = third.clone();
        a.wait_state("reloaded: the disk's text, clean", MIN, move |st| {
            active_text(st) == want && clean(st)
        })?;
        Ok(())
    })
}

/// Typed after `o`, then `k.` puts it on a line again (hardening U).
const DOT_LINE: &str = "# vim dot";
/// Typed after `o`; `yyp$i`, Backspace, `y` and Esc make the copy [`BS_DONE`], and `k$.`
/// the line itself (hardening U).
const BS_LINE: &str = "# bs-abc";
const BS_DONE: &str = "# bs-ayc";

/// Whether `text` has lines that are `want` after their indent, one after the other, each
/// ending with `\r\n`.
fn has_lines(text: &str, want: &[&str]) -> bool {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    lines.windows(want.len()).any(|w| {
        w.iter()
            .zip(want)
            .all(|(l, x)| l.strip_suffix("\r\n").map(str::trim_start) == Some(*x))
    })
}

/// The line `O`, `A`, `o`, `J` make (twice after `yyp`), indented as `o` indents it.
const VIM_LINE: &str = "# vim O # A # vim o\r\n";

/// The bare LFs (`\n` without `\r`) in `t`.
fn bare_lf(t: &str) -> usize {
    let b = t.as_bytes();
    (0..b.len())
        .filter(|&i| b[i] == b'\n' && (i == 0 || b[i - 1] != b'\r'))
        .count()
}

/// Typed with Vim off: a precomposed and a combining accent, an emoji with a skin tone,
/// CJK. Left goes back over `字`, and Enter splits the line there.
const WIDE: &str = "é e\u{301} 👍🏽 漢字";
const WIDE_HEAD: &str = "é e\u{301} 👍🏽 漢";
const WIDE_TAIL: &str = "字";
/// Typed after Vim's `o`: Esc lands on `中`, `i` Enter splits before it, `k$x` deletes
/// the flag before the split, both of its regional indicators.
const VIM_WIDE: &str = "# vim ñ🇫🇷中";
const VIM_WIDE_HEAD: &str = "# vim ñ";
const VIM_WIDE_TAIL: &str = "中";

/// Whether a line of `text` ends with `head` and the next one is `tail` after its indent,
/// each ending with `\r\n`.
fn split_after(text: &str, head: &str, tail: &str) -> bool {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    lines.windows(2).any(|w| {
        w[0].strip_suffix("\r\n").is_some_and(|l| l.ends_with(head))
            && w[1].strip_suffix("\r\n").map(str::trim_start) == Some(tail)
    })
}

/// `crlf-line-endings`.
pub fn crlf_line_endings(
    env: &mut Env,
    steps: &mut Vec<String>,
    notes: &mut Vec<String>,
) -> Res<()> {
    let project = project_copy(env, "crlf-line-endings", "library")?;
    let money = project.join("lib/sample_bank/money.ex");
    let crlf = read(&money)?.replace("\r\n", "\n").replace('\n', "\r\n");
    std::fs::write(&money, &crlf).map_err(|e| e.to_string())?;
    let account = project.join("lib/sample_bank/account.ex");
    let account_text = read(&account)?;
    if account_text.contains('\r') {
        return Err("account.ex should be LF".into());
    }
    let copied: Vec<&str> = account_text.lines().take(2).collect();
    let mut spec = env.spec("crlf-line-endings", vec![s(&project), s(&money)], &project);
    spec.env.push(("IRIDIS_TRUST_FOR_PERF".into(), "1".into()));
    let (c0, c1) = (copied[0].to_owned(), copied[1].to_owned());
    drive(env, &spec, 0, steps, notes, |a, notes| {
        wait_open(a, &project)?;
        a.wait_state("the editor has focus", MIN, |st| st["focus"] == "editor")?;

        // Enter.
        go_to_text(a, "@enforce_keys [:cents]")?;
        a.key("end")?;
        a.key("enter")?;
        type_q(a, "# after Enter")?;
        a.wait_state("typed after Enter", MIN, |st| {
            active_text(st).contains("# after Enter")
        })?;

        // Non-ASCII text, and Enter between two of its characters (hardening R, ADR 1190).
        a.key("enter")?;
        type_q(a, WIDE)?;
        a.key("left")?;
        a.key("enter")?;
        a.wait_state("Enter split the wide text", MIN, |st| {
            split_after(active_text(st), WIDE_HEAD, WIDE_TAIL)
        })?;

        // A paste of two lines copied from an LF file.
        go_to_file(a, "account.ex", "lib/sample_bank/account.ex")?;
        a.key("secondary-home")?;
        a.key("shift-down")?;
        a.key("shift-down")?;
        a.key("secondary-c")?;
        a.frames(2)?;
        go_to_file(a, "money.ex", "lib/sample_bank/money.ex")?;
        go_to_text(a, "@typedoc")?;
        a.key("secondary-v")?;
        let (p0, p1) = (c0.clone(), c1.clone());
        a.wait_state("the copied lines pasted", MIN, move |st| {
            let t = active_text(st);
            t.contains(&format!("{p0}\r\n{p1}\r\n"))
        })?;

        // Vim: o, O, A, J, yyp.
        a.palette("Toggle Vim Mode")?;
        wait_vim(a, "NORMAL")?;
        let at = |a: &App, needle: &str| -> Res<usize> {
            let st = a.state().ok_or("no probe state")?;
            active_text(&st)
                .lines()
                .position(|l| l.contains(needle))
                .map(|l| l + 1)
                .ok_or_else(|| format!("{needle:?} not in the buffer"))
        };
        let l = at(a, "defstruct cents: 0")?;
        vim_cmd(a, &format!(":{l}"))?;
        vim_keys(a, "o")?;
        wait_vim(a, "INSERT")?;
        type_q(a, "# vim o")?;
        a.key("escape")?;
        wait_vim(a, "NORMAL")?;
        vim_keys(a, "O")?;
        wait_vim(a, "INSERT")?;
        type_q(a, "# vim O")?;
        a.key("escape")?;
        wait_vim(a, "NORMAL")?;
        vim_keys(a, "A")?;
        wait_vim(a, "INSERT")?;
        type_q(a, " # A")?;
        a.key("escape")?;
        wait_vim(a, "NORMAL")?;
        vim_keys(a, "J")?;
        vim_keys(a, "yyp")?;
        a.wait_state("the Vim changes are in", MIN, |st| {
            active_text(st).matches(VIM_LINE).count() == 2
        })?;
        // Esc steps back over a whole cluster, Enter splits there, `x` takes a whole flag.
        vim_keys(a, "o")?;
        wait_vim(a, "INSERT")?;
        type_q(a, VIM_WIDE)?;
        a.key("escape")?;
        wait_vim(a, "NORMAL")?;
        vim_keys(a, "i")?;
        wait_vim(a, "INSERT")?;
        a.key("enter")?;
        a.key("escape")?;
        wait_vim(a, "NORMAL")?;
        vim_keys(a, "k$x")?;
        a.wait_state("the wide Vim line split, its flag gone", MIN, |st| {
            split_after(active_text(st), VIM_WIDE_HEAD, VIM_WIDE_TAIL)
        })?;
        // `o` then `k.`: the line again above it, both ending in CRLF (on main, a blank
        // line and the next line joined to the text). Below the split line's tail, which
        // the saved file is checked for.
        vim_keys(a, "jo")?;
        wait_vim(a, "INSERT")?;
        type_q(a, DOT_LINE)?;
        a.key("escape")?;
        wait_vim(a, "NORMAL")?;
        vim_keys(a, "k.")?;
        a.wait_state("o then k. made two lines", MIN, |st| {
            has_lines(active_text(st), &[DOT_LINE, DOT_LINE])
        })?;
        // Backspace past where the insert began, then `.` on a copy of the line (on main
        // `.` deleted the character after the cursor: `-aby`).
        vim_keys(a, "o")?;
        wait_vim(a, "INSERT")?;
        type_q(a, BS_LINE)?;
        a.key("escape")?;
        wait_vim(a, "NORMAL")?;
        vim_keys(a, "yyp$i")?;
        wait_vim(a, "INSERT")?;
        a.key("backspace")?;
        type_q(a, "y")?;
        a.key("escape")?;
        wait_vim(a, "NORMAL")?;
        vim_keys(a, "k$.")?;
        a.wait_state("Backspace then . on the line above", MIN, |st| {
            has_lines(active_text(st), &[BS_DONE, BS_DONE])
        })?;
        a.palette("Toggle Vim Mode")?;
        a.frames(2)?;

        save(a)?;
        let disk = read(&money)?;
        let bare = bare_lf(&disk);
        notes.push(format!(
            "saved: {} bytes, {} CRLF, {bare} bare LF",
            disk.len(),
            disk.matches("\r\n").count()
        ));
        if bare != 0 {
            let first = disk
                .lines()
                .zip(disk.split_inclusive('\n'))
                .find(|(_, raw)| !raw.ends_with("\r\n") && raw.ends_with('\n'))
                .map(|(l, _)| l.to_owned());
            return Err(format!(
                "{bare} bare LF in the saved file; first: {first:?}"
            ));
        }
        for want in ["# after Enter\r\n".to_owned(), format!("{c0}\r\n{c1}\r\n")] {
            if !disk.contains(&want) {
                return Err(format!("the saved file lacks {want:?}"));
            }
        }
        if !split_after(&disk, WIDE_HEAD, WIDE_TAIL)
            || !split_after(&disk, VIM_WIDE_HEAD, VIM_WIDE_TAIL)
        {
            return Err("the saved file lacks the split wide lines".into());
        }
        if disk.matches(VIM_LINE).count() != 2 {
            return Err(format!("the saved file lacks two {VIM_LINE:?}"));
        }
        Ok(())
    })
}
