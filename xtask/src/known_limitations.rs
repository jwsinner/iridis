//! `cargo xtask known-limitations [--check]`: render `docs/alpha/known-limitations.md` from
//! `docs/spec/tickets.md` and `docs/progress.md` (F-05a, ADR 0635).
//!
//! What it collects, so the page follows the tickets with no hand edits:
//!
//! - **Not in the alpha yet:** user-facing tickets in §7 (Phases B–F and the queues after
//!   them) whose status is `ready`, `blocked` or `later`. Epics, Phase A spikes and the
//!   internal series (`A-`, `P-` performance, `Q-` test quality, `F-` release work) are left
//!   out: they are not features a tester can miss.
//! - **Checked on Linux only:** tickets "done on Linux" whose status still waits for macOS
//!   or Windows.
//! - **Open items:** in each user-facing ticket's last entry in the progress log (the merge
//!   note when there is one), the items under **Open**, **Not done**, **Left open**,
//!   **Deferred**, **Leftovers** and **Pending**, without the process items (checks by the
//!   founder or the lead, pointers to a report). F-03a's end-to-end findings are listed
//!   the same way, though it is release work: they are limitations a tester meets.
//!
//! The output has no date, so `--check` fails only when the sources changed.

use std::fmt::Write as _;
use std::fs;

use crate::util::{Res, root};

const OUT: &str = "docs/alpha/known-limitations.md";

/// Ticket series a tester sees: editing (B), workflow (C), tests (D), runtime (E),
/// debugger (DBG) and the design pass (U).
const USER_FACING: &[&str] = &["B", "C", "D", "E", "DBG", "U", "V", "N", "O"];

/// Internal tickets whose open items are product limitations all the same: F-03a's
/// journeys, crash cases and soak record what they found but did not fix.
const FINDINGS: &[&str] = &["F-03a"];

/// Labels of the progress log's open-item bullets.
const OPEN_LABELS: &[&str] = &[
    "Open",
    "Not done",
    "Left open",
    "Deferred",
    "Leftovers",
    "Pending",
    "Not landed",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ticket {
    pub id: String,
    pub title: String,
    pub status: String,
}

/// The tickets of §7 onwards with their status line (`**Status:** …`; none: empty).
pub fn tickets(md: &str) -> Vec<Ticket> {
    let mut out: Vec<Ticket> = Vec::new();
    let mut in_scope = false;
    for line in md.lines() {
        if let Some(h) = line.strip_prefix("## ") {
            in_scope = h.trim_start().starts_with('7');
            continue;
        }
        if !in_scope {
            continue;
        }
        if let Some(h) = line.strip_prefix("### ") {
            if let Some((id, title)) = h.split_once(" — ")
                && is_id(id.trim())
            {
                out.push(Ticket {
                    id: id.trim().to_owned(),
                    title: title.trim().to_owned(),
                    status: String::new(),
                });
            }
            continue;
        }
        if let Some(t) = out.last_mut()
            && t.status.is_empty()
            && let Some(s) = line.trim().strip_prefix("**Status:**")
        {
            t.status = s.trim().to_owned();
        }
    }
    out
}

/// `C-16`, `DBG-07`, `C-18b`, `F-05a`: letters, a dash, digits, then lowercase letters.
fn is_id(s: &str) -> bool {
    let Some((series, num)) = s.split_once('-') else {
        return false;
    };
    !series.is_empty()
        && series.chars().all(|c| c.is_ascii_uppercase())
        && num.starts_with(|c: char| c.is_ascii_digit())
        && num
            .chars()
            .all(|c| c.is_ascii_digit() || c.is_ascii_lowercase())
}

fn series(id: &str) -> &str {
    id.split_once('-').map_or(id, |(s, _)| s)
}

fn user_facing(id: &str) -> bool {
    USER_FACING.contains(&series(id))
}

/// The status's first words, lowercased: `ready (lead, …)` → `ready`.
fn state(status: &str) -> String {
    status
        .split(['(', '·', ';', '.', ','])
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
}

fn not_yet(t: &Ticket) -> bool {
    let s = state(&t.status);
    ["ready", "blocked", "later", "queued"]
        .iter()
        .any(|w| s == *w || s.starts_with(&format!("{w} ")))
}

fn linux_only(t: &Ticket) -> bool {
    let s = t.status.to_ascii_lowercase();
    s.starts_with("done on linux")
        && (s.contains("awaiting") || s.contains("pending"))
        && (s.contains("macos") || s.contains("windows"))
}

/// The open items of the last progress-log entry about `id` that has any (the merge note
/// first; when it only points elsewhere, the ticket's own report before it).
pub fn open_items(progress: &str, id: &str) -> Vec<String> {
    let lines: Vec<&str> = progress.lines().collect();
    let head = format!("- **{id} ");
    let head_bold = format!("- **{id}**");
    let starts: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| l.starts_with(&head) || l.starts_with(&head_bold))
        .map(|(i, _)| i)
        .collect();
    for &start in starts.iter().rev() {
        let end = lines[start + 1..]
            .iter()
            .position(|l| l.starts_with("- ") || l.starts_with('#'))
            .map_or(lines.len(), |i| start + 1 + i);
        let items = entry_items(&lines[start + 1..end]);
        if !items.is_empty() {
            return items;
        }
    }
    Vec::new()
}

fn entry_items(entry: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < entry.len() {
        let line = entry[i];
        let indent = indent_of(line);
        let Some(rest) = line.trim_start().strip_prefix("- **") else {
            i += 1;
            continue;
        };
        let Some((label, after)) = rest.split_once("**") else {
            i += 1;
            continue;
        };
        let label = label.trim_end_matches(':').trim();
        if !OPEN_LABELS.contains(&label) {
            i += 1;
            continue;
        }
        let inline = after.trim_start_matches(':').trim();
        if !inline.is_empty() {
            out.extend(split_inline(inline));
        }
        i += 1;
        // Nested bullets (and their continuation lines) belong to the label.
        while i < entry.len() && (entry[i].trim().is_empty() || indent_of(entry[i]) > indent) {
            let l = entry[i].trim();
            if let Some(item) = l.strip_prefix("- ") {
                out.push(item.trim().to_owned());
            } else if !l.is_empty()
                && let Some(last) = out.last_mut()
            {
                last.push(' ');
                last.push_str(l);
            }
            i += 1;
        }
    }
    out.retain(|s| !process_item(s));
    for s in &mut out {
        *s = tidy(s);
    }
    out.retain(|s| !s.is_empty());
    out.dedup();
    out
}

fn indent_of(l: &str) -> usize {
    l.len() - l.trim_start().len()
}

/// An inline list ("a; b; c.") as items. Sentences stay whole.
fn split_inline(s: &str) -> Vec<String> {
    s.split("; ")
        .map(|p| p.trim().to_owned())
        .filter(|p| !p.is_empty())
        .collect()
}

/// Checks by people, pointers to reports or tickets, and budget bookkeeping are not product
/// limitations.
fn process_item(s: &str) -> bool {
    let l = s.to_ascii_lowercase();
    let bare = s.trim().trim_end_matches('.');
    is_id(bare)
        || l.contains("founder")
        || l.contains("adr ")
        || l.contains("budget")
        || l.contains("the lead")
        || l.contains("lead's")
        || l.starts_with("see the ")
        || l.contains("screenshot")
        || l.contains("macos and windows run")
        || l.contains("macos and windows check")
        || l.contains("gated test on macos")
        || l.contains("gated tests on macos")
}

/// One item as a sentence: a capital first letter and a full stop.
fn tidy(s: &str) -> String {
    let s = s.trim().trim_end_matches([';', ',']).trim();
    let mut c = s.chars();
    let Some(first) = c.next() else {
        return String::new();
    };
    let mut out: String = first.to_uppercase().chain(c).collect();
    if !out.ends_with(['.', '!', '?', ')', '`']) {
        out.push('.');
    }
    out
}

/// The page.
pub fn render(tickets_md: &str, progress_md: &str) -> String {
    let all = tickets(tickets_md);
    let mut out = String::new();
    out.push_str(
        "# Iridis alpha: known limitations\n\n\
         <!-- Generated by `cargo xtask known-limitations` from docs/spec/tickets.md and \
         docs/progress.md. Do not edit by hand: change the sources and run it again. -->\n\n\
         This page lists what the alpha does not do yet, what has only been checked on Linux, \
         and the open items each feature shipped with. If you hit something that is not here, \
         please report it (see [Reporting issues](release-notes.md#reporting-issues)).\n",
    );

    out.push_str("\n## Not in the alpha yet\n\n");
    let missing: Vec<&Ticket> = all
        .iter()
        .filter(|t| user_facing(&t.id) && not_yet(t))
        .collect();
    if missing.is_empty() {
        out.push_str("Nothing planned for the alpha is missing.\n");
    }
    for t in &missing {
        let later = state(&t.status).starts_with("later");
        let _ = writeln!(
            out,
            "- {}{} [{}]",
            t.title,
            if later { ", after the alpha" } else { "" },
            t.id
        );
    }

    out.push_str("\n## Checked on Linux only\n\n");
    let linux: Vec<&Ticket> = all
        .iter()
        .filter(|t| user_facing(&t.id) && linux_only(t))
        .collect();
    if linux.is_empty() {
        out.push_str("Every feature has been checked on macOS and Windows too.\n");
    } else {
        out.push_str(
            "These work and are tested on Linux; their macOS and Windows checks are still to \
             come. They are built for all three, so please report anything that differs.\n\n",
        );
    }
    for t in &linux {
        let _ = writeln!(out, "- {} [{}]", t.title, t.id);
    }

    out.push_str("\n## Open items by feature\n");
    let mut any = false;
    for t in all
        .iter()
        .filter(|t| (user_facing(&t.id) && !not_yet(t)) || FINDINGS.contains(&t.id.as_str()))
    {
        let items = open_items(progress_md, &t.id);
        if items.is_empty() {
            continue;
        }
        any = true;
        let _ = writeln!(out, "\n### {} [{}]\n", t.title, t.id);
        for i in items {
            let _ = writeln!(out, "- {i}");
        }
    }
    if !any {
        out.push_str("\nNo open items are recorded.\n");
    }
    out
}

/// The command: write the page, or with `--check` fail when it is out of date.
pub fn cmd(args: &[String]) -> Res<()> {
    let check = match args {
        [] => false,
        [a] if a == "--check" => true,
        _ => return Err("usage: cargo xtask known-limitations [--check]".into()),
    };
    let root = root();
    let read = |p: &str| fs::read_to_string(root.join(p)).map_err(|e| format!("{p}: {e}"));
    let page = render(&read("docs/spec/tickets.md")?, &read("docs/progress.md")?);
    let path = root.join(OUT);
    if check {
        let on_disk = fs::read_to_string(&path).unwrap_or_default();
        if on_disk.replace("\r\n", "\n") != page {
            return Err(format!(
                "{OUT} is out of date: run `cargo xtask known-limitations`"
            ));
        }
        println!("{OUT} is up to date");
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    fs::write(&path, page).map_err(|e| format!("{OUT}: {e}"))?;
    println!("wrote {OUT}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const TICKETS: &str = "\
# T
## 6. Phase A
### A-01 — Repo
**Status:** ready
## 7. Phases B–F
### 7.1 Phase B
### B-01 — Document store
**Depends on:** A-10
### C-20 — Evaluate and trace in the running app
**Status:** ready (alpha feature, 2026-12-19) · **Depends on:** E-01
### C-16 — New Project wizard
**Status:** done on Linux, awaiting the founder's macOS and Windows check (2026-12-19)
### C-18b — Macro viewer in real time
**Status:** done on Linux (2026-12-19)
### P-09 — Debugger budgets
**Status:** ready (lead, 2026-12-19)
### DBG-00 — Debugger epic
**Status:** epic, refined
### DBG-12 — `:int` fallback for OTP 27/28
**Status:** later (ADR 0491)
### DBG-08 — Debug one test
**Status:** done on Linux, awaiting the founder's macOS and Windows check
";

    const PROGRESS: &str = "\
# Progress log
## 2026-12-19
- **DBG-08 done on Linux** (ADRs).
  - **Not done:** an old item; the founder's macOS and Windows checks.
- **DBG-08 merged** (ADRs): debug one test.
  - **Speed:** fast.
  - **Open:**
    - `assert_receive` timeouts still apply while paused.
    - There is no Debug for the whole
      suite or an umbrella.
  - **Lead note:** not an item.
- **C-16 merged**. Files.
  - **Pending:** the founder's check (README).
- **C-18b done on Linux**.
  - **Open:** the echo; the old panel
- **C-18b merged**.
  - **Open:** see the C-18b report.
  - **Deferred:** budgets go to P-09
  - **Leftovers:** DBG-13.
";

    #[test]
    fn tickets_come_from_section_7_with_their_status() {
        let t = tickets(TICKETS);
        let ids: Vec<&str> = t.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "B-01", "C-20", "C-16", "C-18b", "P-09", "DBG-00", "DBG-12", "DBG-08"
            ]
        );
        assert_eq!(t[0].status, "");
        assert!(t[1].status.starts_with("ready (alpha"));
    }

    #[test]
    fn open_items_come_from_the_last_entry_without_process_items() {
        assert_eq!(
            open_items(PROGRESS, "DBG-08"),
            [
                "`assert_receive` timeouts still apply while paused.",
                "There is no Debug for the whole suite or an umbrella."
            ]
        );
        assert!(open_items(PROGRESS, "C-16").is_empty());
        assert_eq!(
            open_items(PROGRESS, "C-18b"),
            ["The echo.", "The old panel."],
            "the merge note only points elsewhere: the report before it"
        );
        assert!(open_items(PROGRESS, "C-99").is_empty());
    }

    #[test]
    fn the_page_sorts_tickets_into_its_sections() {
        let page = render(TICKETS, PROGRESS);
        let section = |name: &str| {
            let start = page.find(name).unwrap();
            let rest = &page[start + name.len()..];
            rest[..rest.find("\n## ").unwrap_or(rest.len())].to_owned()
        };
        let missing = section("## Not in the alpha yet");
        assert!(missing.contains("- Evaluate and trace in the running app [C-20]"));
        assert!(missing.contains("after the alpha [DBG-12]"));
        assert!(!missing.contains("P-09"), "internal series");
        assert!(!missing.contains("DBG-00"), "epic");
        assert!(!missing.contains("A-01"), "Phase A");
        let linux = section("## Checked on Linux only");
        assert!(linux.contains("New Project wizard [C-16]"));
        assert!(linux.contains("Debug one test [DBG-08]"));
        assert!(!linux.contains("C-18b"), "no platform check pending");
        let open = section("## Open items by feature");
        assert!(open.contains("### Debug one test [DBG-08]"));
        assert!(!open.contains("New Project"), "only process items");
        assert!(!page.contains("2026"), "no date in the page");
    }

    #[test]
    fn not_landed_items_are_open_items() {
        let progress = "- **O-01 done on Linux**.\n  - **Not landed:**\n    - The first thing.\n    - The second thing.\n";
        assert_eq!(
            open_items(progress, "O-01"),
            ["The first thing.", "The second thing."]
        );
    }

    #[test]
    fn end_to_end_findings_are_listed() {
        let tickets = "## 7. Phases\n### F-03a — End-to-end journeys\n**Status:** done\n\
                       ### F-05a — Alpha docs\n**Status:** done\n";
        let progress = "- **F-03a done**.\n  - **Open:** a lost offer\n\
                        - **F-05a done**.\n  - **Open:** not a finding\n";
        let page = render(tickets, progress);
        assert!(page.contains("### End-to-end journeys [F-03a]\n\n- A lost offer."));
        assert!(!page.contains("F-05a"));
    }

    #[test]
    fn ids_and_states() {
        for ok in ["C-16", "DBG-07", "C-18b", "F-05a"] {
            assert!(is_id(ok), "{ok}");
        }
        for bad in ["7.1 Phase B", "c-16", "C-", "DBG"] {
            assert!(!is_id(bad), "{bad}");
        }
        assert_eq!(state("ready (lead, 2026-12-19)"), "ready");
        assert_eq!(state("later (ADR 0491)"), "later");
        assert_eq!(state("done on Linux, awaiting"), "done on linux");
    }
}
