//! The report as text (the golden files, and the log), and the keymap.txt block (ADR 0745):
//!
//! ```text
//! # >>> Imported from Neovim (Import from Neovim…). Re-importing replaces this block.
//! # Neovim 0.13.0 · lazy.nvim · 32 plugins · 61 mapped to actions, 12 as keys, 3 options
//! let mapleader = ' '
//! # Find Files (Root Dir) · LazyVim
//! nmap <leader>ff QuickOpen
//! …
//! # <<< End of the Neovim import
//! ```
//!
//! The block goes right after the header line the first time, so the user's own lines
//! below it win over imported ones; re-importing replaces it where it is and leaves every
//! other line alone.

use crate::translate::{Kind, Mode, Outcome, Report, Row};

/// The block's first line starts with this.
pub const BEGIN: &str = "# >>> Imported from Neovim";
/// The block's last line.
pub const END: &str = "# <<< End of the Neovim import";
/// keymap.txt's header (ide-ui's `keymap::HEADER`; a test there checks they agree).
pub const HEADER: &str = "iridis-keymap 1";

fn modes(m: &[Mode]) -> String {
    m.iter().map(|m| m.letter()).collect()
}

/// One row as a report line.
fn row_text(r: &Row) -> String {
    let tick = if r.on { "[x]" } else { "[ ]" };
    let what = match &r.outcome {
        Outcome::Action {
            action, visual, ..
        } => match visual {
            Some(v) => format!("→ {action} (visual: {v})"),
            None => format!("→ {action}"),
        },
        Outcome::Keys { keys, noremap } => match r.kind {
            Kind::Mapping => format!("keys {keys}{}", if *noremap { "" } else { " (remap)" }),
            _ => r.lines.join(" | "),
        },
        Outcome::Same(why) => format!("= {why}"),
        Outcome::Skipped(why) => format!("skipped: {why}"),
    };
    let mut s = match r.kind {
        Kind::Leader => format!("{tick} leader {}  {what}", r.desc.as_deref().unwrap_or("")),
        Kind::Option => format!(
            "{tick} option {}={}  {what}",
            r.lhs,
            r.desc.as_deref().unwrap_or("")
        ),
        Kind::Mapping => {
            let desc = r
                .desc
                .as_deref()
                .map(|d| format!("  \"{d}\""))
                .unwrap_or_default();
            format!(
                "{tick} {:<4} {}  {what}{desc}  ({})",
                modes(&r.modes),
                r.lhs,
                r.from
            )
        }
    };
    for n in &r.notes {
        s.push_str("\n      ");
        s.push_str(n);
    }
    s
}

/// The whole report as text: a summary, the rows in four groups, the notes.
pub fn text(report: &Report) -> String {
    let (a, k, s) = report.counts();
    let h = report.hidden;
    let mut out = format!(
        "Neovim import report\nSource: {}\nMappings: {a} mapped to an action, {k} imported as keys, {s} skipped\nLeft out: {} Neovim defaults, {} plugin-internal (<Plug>), {} which-key groups, {} select/terminal mode only, {} options at Neovim's default\n",
        report.source, h.defaults, h.internal, h.groups, h.other_modes, h.options
    );
    let groups: [(&str, fn(&Row) -> bool); 4] = [
        ("Leader and options", |r| r.kind != Kind::Mapping),
        ("Mapped to an Iridis action", |r| {
            r.kind == Kind::Mapping && matches!(r.outcome, Outcome::Action { .. })
        }),
        ("Imported as keys", |r| {
            r.kind == Kind::Mapping && matches!(r.outcome, Outcome::Keys { .. })
        }),
        ("Skipped", |r| {
            r.kind == Kind::Mapping
                && matches!(r.outcome, Outcome::Skipped(_) | Outcome::Same(_))
        }),
    ];
    for (title, pick) in groups {
        out.push_str(&format!("\n## {title}\n"));
        for r in report.rows.iter().filter(|r| pick(r)) {
            out.push_str(&row_text(r));
            out.push('\n');
        }
    }
    if !report.notes.is_empty() {
        out.push_str("\n## Notes\n");
        for n in &report.notes {
            out.push_str("- ");
            out.push_str(n);
            out.push('\n');
        }
    }
    out
}

/// The keymap.txt block for the ticked rows.
pub fn block(report: &Report) -> String {
    let (a, k, _) = report.counts();
    let on = report.rows.iter().filter(|r| r.on && !r.lines.is_empty());
    let opts = report
        .rows
        .iter()
        .filter(|r| r.on && r.kind == Kind::Option && !r.lines.is_empty())
        .count();
    let mut out = format!(
        "{BEGIN} (Import from Neovim…). Re-importing replaces this block; your own lines below it win.\n# {} · {a} mapped to actions, {k} as keys, {opts} options\n",
        report.source
    );
    let mut off = 0;
    for r in on {
        if r.kind == Kind::Mapping {
            let mut c = String::from("# ");
            if let Some(d) = &r.desc {
                c.push_str(d);
                c.push_str(" · ");
            }
            c.push_str(&r.from);
            out.push_str(&c);
            out.push('\n');
        }
        for l in &r.lines {
            out.push_str(l);
            out.push('\n');
        }
    }
    for r in report.rows.iter().filter(|r| !r.on && r.outcome.imports()) {
        for l in &r.lines {
            if off == 0 {
                out.push_str("# Not imported (turned off in the report):\n");
            }
            off += 1;
            out.push_str("#   ");
            out.push_str(l);
            out.push('\n');
        }
    }
    out.push_str(END);
    out.push('\n');
    out
}

/// keymap.txt with the block put in (`existing`: the file's text, `None` when there is no
/// file; `template`: what a new file starts with). `Err` when the file's first line is not
/// the header: Iridis ignores such a file, and adding a header would turn its other lines
/// on.
pub fn put_block(existing: Option<&str>, template: &str, block: &str) -> Result<String, String> {
    let text = match existing {
        Some(t) if !t.trim().is_empty() => t.to_owned(),
        _ => template.to_owned(),
    };
    let mut lines: Vec<&str> = text.lines().collect();
    if lines.first().map(|l| l.trim()) != Some(HEADER) {
        return Err(format!(
            "keymap.txt does not start with `{HEADER}`, so Iridis does not read it; fix its first line, then import again"
        ));
    }
    let begin = lines.iter().position(|l| l.starts_with(BEGIN));
    let end = begin.and_then(|b| {
        lines[b..]
            .iter()
            .position(|l| l.trim() == END)
            .map(|e| b + e)
    });
    let block_lines: Vec<&str> = block.lines().collect();
    match (begin, end) {
        (Some(b), Some(e)) => {
            lines.splice(b..=e, block_lines);
        }
        (Some(_), None) => {
            return Err(format!(
                "keymap.txt has the start of an imported block but not its end line `{END}`; fix it, then import again"
            ));
        }
        _ => {
            // Right after the header (and the template's comment lines that follow it).
            let at = 1 + lines[1..]
                .iter()
                .take_while(|l| l.starts_with('#') && !l.starts_with(BEGIN))
                .count();
            let at = if existing.is_none_or(|t| t.trim().is_empty()) {
                lines.len()
            } else {
                at
            };
            lines.splice(at..at, block_lines);
        }
    }
    let mut out = lines.join("\n");
    out.push('\n');
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TPL: &str = "iridis-keymap 1\n# comment\n#   QuickOpen\n";

    #[test]
    fn the_block_goes_in_once_and_is_replaced() {
        let b1 = format!("{BEGIN} x\nnmap a QuickOpen\n{END}\n");
        let b2 = format!("{BEGIN} y\nnmap b QuickOpen\n{END}\n");
        let new = put_block(None, TPL, &b1).unwrap();
        assert!(new.starts_with("iridis-keymap 1\n# comment\n#   QuickOpen\n# >>>"));
        let mine = "iridis-keymap 1\n# my keys\nsecondary-e QuickOpen\nnmap x y\n";
        let once = put_block(Some(mine), TPL, &b1).unwrap();
        assert_eq!(
            once,
            format!("iridis-keymap 1\n# my keys\n{b1}secondary-e QuickOpen\nnmap x y\n")
        );
        let twice = put_block(Some(&once), TPL, &b2).unwrap();
        assert_eq!(
            twice,
            format!("iridis-keymap 1\n# my keys\n{b2}secondary-e QuickOpen\nnmap x y\n")
        );
        assert!(put_block(Some("nmap x y\n"), TPL, &b1).is_err());
        let broken = format!("iridis-keymap 1\n{BEGIN}\nnmap a b\n");
        assert!(put_block(Some(&broken), TPL, &b1).is_err());
    }
}
