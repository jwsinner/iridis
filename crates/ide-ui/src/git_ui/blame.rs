//! What the blame gutter shows for each commit (C-09b; ADR 0823): the date and author on
//! the first line of each run of lines, the commit in the tooltip, and an age step that
//! tints the run's bar. Built once per blame off the UI thread; the gutter only indexes it.

use gpui_kit::SharedString;
use ide_git::{Blame, BlameCommit};

/// One commit's texts.
#[derive(Clone, Debug)]
pub struct CommitLabel {
    /// `2024-05-01  Ada Lovelace` (or `Not Committed Yet`).
    pub left: SharedString,
    /// Short id, author, date and age, then the summary.
    pub tip: SharedString,
    /// 0 (newest) to 4 (oldest) across the file's commits; uncommitted lines are 0.
    pub age: u8,
    /// Not committed yet.
    pub uncommitted: bool,
}

/// The labels of `blame`'s commits (same order as [`Blame::commits`]). `now`: seconds since
/// the epoch.
pub fn labels(blame: &Blame, now: i64) -> Vec<CommitLabel> {
    let (lo, hi) = blame
        .commits
        .iter()
        .filter(|c| !c.is_uncommitted())
        .fold((i64::MAX, i64::MIN), |(lo, hi), c| {
            (lo.min(c.author_time), hi.max(c.author_time))
        });
    blame
        .commits
        .iter()
        .map(|c| label(c, now, lo, hi))
        .collect()
}

fn label(c: &BlameCommit, now: i64, lo: i64, hi: i64) -> CommitLabel {
    if c.is_uncommitted() {
        return CommitLabel {
            left: "Not Committed Yet".into(),
            tip: "Not committed yet: changed in the working copy or the editor.".into(),
            age: 0,
            uncommitted: true,
        };
    }
    let date = date(c.author_time, &c.author_tz);
    let left = format!("{date}  {}", c.author);
    let tip = format!(
        "{}  {} <{}>\n{date} ({})\n\n{}",
        c.short_id(),
        c.author,
        c.author_mail,
        ago(c.author_time, now),
        c.summary
    );
    // Newest 0 … oldest 4, linear over the file's span of commit times.
    let age = if hi > lo {
        (((hi - c.author_time) as f64 / (hi - lo) as f64) * 4.0).round() as u8
    } else {
        0
    };
    CommitLabel {
        left: left.into(),
        tip: tip.into(),
        age: age.min(4),
        uncommitted: false,
    }
}

/// `+0130` → seconds east of UTC.
fn tz_offset(tz: &str) -> i64 {
    let b = tz.as_bytes();
    if b.len() != 5 {
        return 0;
    }
    let sign = match b[0] {
        b'+' => 1,
        b'-' => -1,
        _ => return 0,
    };
    let n = |i: usize| i64::from(b[i].wrapping_sub(b'0'));
    if !b[1..].iter().all(u8::is_ascii_digit) {
        return 0;
    }
    sign * ((n(1) * 10 + n(2)) * 3600 + (n(3) * 10 + n(4)) * 60)
}

/// The author's calendar date (`2024-05-01`) in their time zone, as `git blame` shows it.
pub fn date(t: i64, tz: &str) -> String {
    let (y, m, d) = civil((t + tz_offset(tz)).div_euclid(86_400));
    format!("{y:04}-{m:02}-{d:02}")
}

/// Days since 1970-01-01 → (year, month, day): Howard Hinnant's `civil_from_days`.
fn civil(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// `3 days ago`, `2 months ago`, `just now`.
pub fn ago(t: i64, now: i64) -> String {
    let s = (now - t).max(0);
    let (n, unit) = match s {
        0..60 => return "just now".to_owned(),
        60..3_600 => (s / 60, "minute"),
        3_600..86_400 => (s / 3_600, "hour"),
        86_400..2_592_000 => (s / 86_400, "day"),
        2_592_000..31_536_000 => (s / 2_592_000, "month"),
        _ => (s / 31_536_000, "year"),
    };
    format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_follow_the_author_zone() {
        assert_eq!(date(0, "+0000"), "1970-01-01");
        // 2024-02-29 23:30 UTC is already March 1st in +0100.
        assert_eq!(date(1_709_249_400, "+0000"), "2024-02-29");
        assert_eq!(date(1_709_249_400, "+0100"), "2024-03-01");
        assert_eq!(date(1_709_249_400, "-0800"), "2024-02-29");
        assert_eq!(date(951_782_400, "+0000"), "2000-02-29");
    }

    #[test]
    fn ages_read_naturally() {
        assert_eq!(ago(100, 100), "just now");
        assert_eq!(ago(0, 60), "1 minute ago");
        assert_eq!(ago(0, 7_200), "2 hours ago");
        assert_eq!(ago(0, 86_400 * 3), "3 days ago");
        assert_eq!(ago(0, 86_400 * 65), "2 months ago");
        assert_eq!(ago(0, 86_400 * 800), "2 years ago");
    }
}
