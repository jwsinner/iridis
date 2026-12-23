//! "Disable for this line": Credo's config comments, in the project's own style (ADR 0836).
//!
//! Credo reads `# credo:disable-for-next-line [Check]` (the line below),
//! `# credo:disable-for-previous-line [Check]` (the line above), `disable-for-lines:N` and
//! `disable-for-this-file` (Credo 1.7's `Credo.Check.ConfigComment`, MIT: behaviour only).
//! A project that already disables checks has a habit: above or below the line, with the
//! check's name or without it. [`CommentStyle::detect`] reads that habit from the project's
//! own comments, and [`disable_fix`] writes the comment the same way, at the line's
//! indentation, as one [`Fix`] of the reported line (N-01's record, ADR 0694: the line is
//! replaced by itself plus the comment line, so it previews and undoes as one edit).

use crate::explain::Fix;

/// Where the comment goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    /// `# credo:disable-for-next-line` on the line above (Credo's documented default).
    Above,
    /// `# credo:disable-for-previous-line` on the line below.
    Below,
}

/// How the project writes its disable comments.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommentStyle {
    /// Above or below.
    pub placement: Placement,
    /// With the check's module name (only that check is disabled) or without (every check
    /// on the line).
    pub names_check: bool,
}

impl Default for CommentStyle {
    /// Above, naming the check: the narrowest comment.
    fn default() -> Self {
        Self {
            placement: Placement::Above,
            names_check: true,
        }
    }
}

impl CommentStyle {
    /// The style most of the project's line comments use (`texts`: its sources). Ties and
    /// projects without any keep the default (above, naming the check). Only line
    /// comments count (`next-line`, `previous-line`); `disable-for-lines` and
    /// `disable-for-this-file` say nothing about a single line.
    pub fn detect<'a>(texts: impl IntoIterator<Item = &'a str>) -> CommentStyle {
        let (mut above, mut below, mut named, mut bare) = (0u32, 0u32, 0u32, 0u32);
        for text in texts {
            for line in text.lines() {
                let Some(at) = line.find("credo:disable-for-") else {
                    continue;
                };
                if !line[..at].trim_end().ends_with('#') {
                    continue;
                }
                let rest = &line[at + "credo:disable-for-".len()..];
                let param = if let Some(p) = rest.strip_prefix("next-line") {
                    above += 1;
                    p
                } else if let Some(p) = rest.strip_prefix("previous-line") {
                    below += 1;
                    p
                } else {
                    continue;
                };
                if param.trim().is_empty() {
                    bare += 1;
                } else {
                    named += 1;
                }
            }
        }
        CommentStyle {
            placement: if below > above {
                Placement::Below
            } else {
                Placement::Above
            },
            names_check: bare <= named,
        }
    }

    /// The comment text (without indentation) that disables `check` on the line.
    pub fn comment(&self, check: &str) -> String {
        let what = match self.placement {
            Placement::Above => "next-line",
            Placement::Below => "previous-line",
        };
        if self.names_check {
            format!("# credo:disable-for-{what} {check}")
        } else {
            format!("# credo:disable-for-{what}")
        }
    }
}

/// The fix that disables `check` for `line` (its text, without the line break), in
/// `style`, with `eol` (`"\n"` or `"\r\n"`) between the two lines. `None` for a blank line
/// (nothing to anchor the edit to).
pub fn disable_fix(check: &str, line: &str, style: &CommentStyle, eol: &str) -> Option<Fix> {
    let code = line.trim();
    if code.is_empty() {
        return None;
    }
    let indent = &line[..line.len() - line.trim_start().len()];
    let comment = style.comment(check);
    let replace = match style.placement {
        Placement::Above => format!("{comment}{eol}{indent}{code}"),
        Placement::Below => format!("{code}{eol}{indent}{comment}"),
    };
    let short = check.rsplit('.').next().unwrap_or(check);
    Some(Fix {
        label: format!("Disable {short} for This Line"),
        find: code.to_owned(),
        replace,
    })
}
