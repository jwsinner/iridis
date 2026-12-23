//! Breakpoints that follow line edits (ADR 0984).
//!
//! A breakpoint marks a line of code, not a line number: inserting or deleting lines above
//! it moves it with its code, as in IntelliJ and VS Code. The editor turns each text edit
//! that changes the line count into a [`LineEdit`]; [`shift`] maps a line through it. An
//! edit that stays on one line (typing, the common keystroke) moves nothing and is never
//! turned into a `LineEdit` at all, so the typing path pays one comparison per edit.

/// One edit, in zero-based rows of the text before it (`start`, `old_end`) and after it
/// (`new_end`), as the editor reports edits (tree-sitter's `InputEdit` positions).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineEdit {
    /// The row the edit starts on.
    pub start: u32,
    /// The edit starts before the row's code: at its first column, or after only spaces
    /// and tabs. Lines inserted there push the row's code down with them.
    pub before_code: bool,
    /// The row the replaced text ended on.
    pub old_end: u32,
    /// The row the inserted text ends on.
    pub new_end: u32,
}

impl LineEdit {
    /// Whether the edit can move a line at all (it changes the row count, or inserts rows
    /// in front of a line's code).
    pub fn moves_lines(&self) -> bool {
        self.old_end != self.new_end || (self.before_code && self.new_end > self.start)
    }
}

/// Where the code at zero-based `row` is after `e`. A row whose line the edit deleted (or
/// joined into the line above) lands on the row the edit leaves there, as VS Code keeps a
/// breakpoint on a deleted line.
pub fn shift(row: u32, e: &LineEdit) -> u32 {
    if row < e.start {
        return row;
    }
    if row == e.start {
        // Lines typed in front of the row's code push it down; anything else (typing in
        // the line, Enter at its end, deleting the lines after it) keeps it on its row.
        if e.before_code && e.old_end == e.start {
            return e.new_end;
        }
        return row;
    }
    if row > e.old_end {
        // Below the edit: moves by the rows it added or removed.
        return (row as i64 + e.new_end as i64 - e.old_end as i64).max(0) as u32;
    }
    // Inside the replaced rows: kept at the same offset while the new text is that long
    // (a formatter's rewrite of a block keeps its breakpoints on their lines), else on the
    // last new row (a deletion joins it into the row the edit starts on).
    e.start + (row - e.start).min(e.new_end - e.start.min(e.new_end))
}

/// `line` (1-based) after `edits`, applied in order.
pub fn shift_line(line: u32, edits: &[LineEdit]) -> u32 {
    let mut row = line.saturating_sub(1);
    for e in edits {
        row = shift(row, e);
    }
    row + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(start: u32, before_code: bool, old_end: u32, new_end: u32) -> LineEdit {
        LineEdit {
            start,
            before_code,
            old_end,
            new_end,
        }
    }

    #[test]
    fn lines_above_move_it_lines_below_do_not() {
        // Line 10 is row 9. Enter at the end of row 3: one row more above.
        assert_eq!(shift_line(10, &[e(3, false, 3, 4)]), 11);
        // Three lines pasted at the start of row 0.
        assert_eq!(shift_line(10, &[e(0, true, 0, 3)]), 13);
        // Rows 2..=4 deleted (from row 2 col 0 to row 5 col 0).
        assert_eq!(shift_line(10, &[e(2, true, 5, 2)]), 7);
        // Edits below the line change nothing.
        assert_eq!(
            shift_line(10, &[e(12, false, 12, 20), e(10, true, 15, 10)]),
            10
        );
        // Typing on its own line never moves it.
        assert_eq!(shift_line(10, &[e(9, false, 9, 9)]), 10);
        assert!(!e(9, false, 9, 9).moves_lines());
        assert!(!e(9, true, 9, 9).moves_lines());
    }

    #[test]
    fn its_own_line() {
        // Enter in front of its code (col 0 or in the indent): the code moves down.
        assert_eq!(shift_line(10, &[e(9, true, 9, 10)]), 11);
        // Enter at the end or inside the code: the line stays.
        assert_eq!(shift_line(10, &[e(9, false, 9, 10)]), 10);
        // The line deleted (`dd`: row 9 col 0 to row 10 col 0): it stays on row 9, which
        // now holds the next line.
        assert_eq!(shift_line(10, &[e(9, true, 10, 9)]), 10);
        // Backspace at the start of its line joins it into the line above.
        assert_eq!(shift_line(10, &[e(8, false, 9, 8)]), 9);
        // The lines from row 5 to row 12 deleted: it lands on row 5.
        assert_eq!(shift_line(10, &[e(5, false, 12, 5)]), 6);
    }

    #[test]
    fn a_rewrite_keeps_lines_where_it_can() {
        // A formatter replaces rows 0..=20 with 21 rows: lines stay.
        assert_eq!(shift_line(10, &[e(0, true, 20, 20)]), 10);
        // ...with 5 rows: clamped into them.
        assert_eq!(shift_line(10, &[e(0, true, 20, 4)]), 5);
        // Several edits in order: one row added above, then row 0 deleted.
        assert_eq!(shift_line(10, &[e(2, false, 2, 3), e(0, true, 1, 0)]), 10);
    }
}
