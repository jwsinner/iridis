//! The console of a pipe-mode run (`mix run --no-halt`, `mix phx.server`): its stdout and
//! stderr as lines, appended on the reader threads and drawn by a virtualized list.
//!
//! Appending costs what arrived (no re-split of the whole buffer); ANSI escapes are dropped
//! (Logger colours) with a state machine that survives chunk boundaries; a carriage return
//! without a line feed rewrites the current line (progress output), and so do the
//! redraws of multi-line progress: cursor up (`ESC [ n A`, `ESC [ n F`) rewrites the lines
//! it moves over, column 1 (`ESC [ G`) and erase line (`ESC [ 2 K`) act as a carriage
//! return (JB-31, ADR 1142). Lines the cursor moves up over are kept until written: cursor
//! down (`ESC [ n B`, `ESC [ n E`) and line feeds move back over them, so a program that
//! redraws one line and goes back down keeps the lines below (ADR 1161). The text is
//! bounded by [`LOG_CAP`]: past it the oldest half is dropped and counted; one line is
//! bounded by [`LINE_CAP`] (a longer one continues on the next).
//!
//! The readable view takes only **settled** lines ([`LogBuf::settled`]): complete lines a
//! redraw can no longer reach. Before the first cursor-up every complete line is settled;
//! after one, the last lines as far up as a redraw has reached wait, and the view shows
//! them as its tail. A line rewritten after the view took it is reported once by
//! [`LogBuf::take_rewritten`], so the view takes its final text again (ADR 1161).

/// Bytes of console text kept per run.
pub const LOG_CAP: usize = 4 << 20;

/// Longest line kept (bytes); a program that never ends its line continues on a new one.
pub const LINE_CAP: usize = 64 << 10;

/// Marks a cursor-up in the cleaned bytes (a raw SUB in the output is dropped).
const UP: u8 = 0x1a;
/// Marks a cursor-down (a raw byte 0x19 in the output is dropped too).
const DOWN: u8 = 0x19;

/// Most lines one cursor-up moves over.
const MAX_UP: u32 = 1024;

/// Height of the screen a redraw may reach, in lines: as in a terminal, the cursor stops at
/// the top of the screen, so a line further up than this is never rewritten.
const SCREEN: usize = 100;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Lex {
    #[default]
    Text,
    /// After ESC.
    Escape,
    /// In `ESC [ …` until the final byte.
    Csi,
    /// In `ESC ] …` until BEL or ST.
    Osc,
    /// ESC seen inside an OSC (ST is `ESC \`).
    OscEscape,
}

/// See the module docs.
#[derive(Debug, Default)]
pub struct LogBuf {
    text: String,
    /// Start of each line in `text` (the last one is the open line).
    starts: Vec<u32>,
    esc: Lex,
    /// An incomplete UTF-8 sequence from the end of the last chunk.
    carry: Vec<u8>,
    /// A `\r` was seen: the next byte decides between CRLF and a line rewrite.
    cr: bool,
    /// The numeric parameter of the CSI sequence being read.
    csi_n: u32,
    /// Index in `starts` of the top line of the screen: cursor-up stops there.
    top: usize,
    /// Lines below the cursor's line, top first, after a cursor-up: kept until a redraw
    /// writes them (the cursor's line is the last line of `text`).
    below: std::collections::VecDeque<String>,
    /// The cursor's line as it was when the cursor came to it from below or above, to tell
    /// at departure whether it was rewritten.
    arrived: Option<String>,
    /// How many lines above the last one a cursor-up has reached (at most [`SCREEN`]): the
    /// lines a redraw may still change.
    reach: usize,
    /// The first line (absolute, counting dropped lines) rewritten since the last
    /// [`take_rewritten`](Self::take_rewritten).
    rewritten: Option<u64>,
    dropped_lines: u64,
    scratch: Vec<u8>,
}

impl LogBuf {
    /// An empty console.
    pub fn new() -> LogBuf {
        LogBuf {
            starts: vec![0],
            ..LogBuf::default()
        }
    }

    /// Lines dropped from the front (cap).
    pub fn dropped_lines(&self) -> u64 {
        self.dropped_lines
    }

    /// Lines, including a non-empty open last line.
    pub fn len(&self) -> usize {
        self.starts.len() + self.below.len() - usize::from(self.open_line().is_empty())
    }

    /// Lines ended by a line break.
    pub fn complete(&self) -> usize {
        self.starts.len() + self.below.len() - 1
    }

    /// Complete lines no redraw can change any more: the readable view takes only those
    /// (O-01, ADR 1161). All complete lines until the program first moves the cursor up.
    pub fn settled(&self) -> usize {
        let complete = self.complete();
        complete
            .saturating_sub(self.reach)
            .max(self.top.min(complete))
    }

    /// The first line (absolute) rewritten since the last call, if any: a line the
    /// readable view may already have taken with older text.
    pub fn take_rewritten(&mut self) -> Option<u64> {
        self.rewritten.take()
    }

    /// The program's output ended: nothing waits for a redraw any more.
    pub fn settle(&mut self) {
        self.reach = 0;
    }

    /// The open last line (no line break yet; empty when none).
    pub fn open_line(&self) -> &str {
        if let Some(l) = self.below.back() {
            return l;
        }
        let a = self.starts.last().map_or(0, |&s| s as usize);
        &self.text[a.min(self.text.len())..]
    }

    /// Line `i` (without its line break).
    pub fn line(&self, i: usize) -> &str {
        let Some(&a) = self.starts.get(i) else {
            return self
                .below
                .get(i - self.starts.len())
                .map_or("", String::as_str);
        };
        let b = self
            .starts
            .get(i + 1)
            .map_or(self.text.len(), |&e| e as usize - 1);
        &self.text[a as usize..b.max(a as usize)]
    }

    /// The whole retained text.
    #[cfg(test)]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Appends program output (any chunking).
    pub fn push(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let mut clean = std::mem::take(&mut self.scratch);
        clean.clear();
        clean.append(&mut self.carry);
        for &b in bytes {
            match self.esc {
                Lex::Text => match b {
                    0x1b => self.esc = Lex::Escape,
                    UP | DOWN => {}
                    _ => clean.push(b),
                },
                Lex::Escape => {
                    self.esc = match b {
                        b'[' => {
                            self.csi_n = 0;
                            Lex::Csi
                        }
                        b']' => Lex::Osc,
                        _ => Lex::Text,
                    }
                }
                Lex::Csi => match b {
                    b';' => self.csi_n = 0,
                    b'0'..=b'9' => {
                        self.csi_n = (self.csi_n * 10 + u32::from(b - b'0')).min(MAX_UP);
                    }
                    b'A' | b'F' => {
                        clean.extend(std::iter::repeat_n(UP, self.csi_n.max(1) as usize));
                        self.esc = Lex::Text;
                    }
                    // Down keeps the column (approximated: the line's end); next line goes
                    // to column 1.
                    b'B' => {
                        clean.extend(std::iter::repeat_n(DOWN, self.csi_n.max(1) as usize));
                        self.esc = Lex::Text;
                    }
                    b'E' => {
                        clean.extend(std::iter::repeat_n(DOWN, self.csi_n.max(1) as usize));
                        clean.push(b'\r');
                        self.esc = Lex::Text;
                    }
                    b'G' => {
                        clean.push(b'\r');
                        self.esc = Lex::Text;
                    }
                    b'K' if self.csi_n == 2 => {
                        clean.push(b'\r');
                        self.esc = Lex::Text;
                    }
                    0x40..=0x7e => self.esc = Lex::Text,
                    _ => {}
                },
                Lex::Osc => match b {
                    0x07 => self.esc = Lex::Text,
                    0x1b => self.esc = Lex::OscEscape,
                    _ => {}
                },
                Lex::OscEscape => self.esc = if b == b'\\' { Lex::Text } else { Lex::Osc },
            }
        }
        // Keep an incomplete UTF-8 sequence for the next chunk.
        let valid = match std::str::from_utf8(&clean) {
            Ok(_) => clean.len(),
            Err(e) if e.error_len().is_none() => e.valid_up_to(),
            Err(_) => clean.len(),
        };
        self.carry.extend_from_slice(&clean[valid..]);
        clean.truncate(valid);
        let s = String::from_utf8_lossy(&clean);
        for ch in s.chars() {
            // A cursor move after a carriage return keeps it pending for the line it goes to.
            if self.cr && !matches!(ch, '\u{1a}' | '\u{19}') {
                self.cr = false;
                if ch != '\n' {
                    // A lone CR: the line is rewritten from its start.
                    let open = *self.starts.last().unwrap_or(&0) as usize;
                    self.text.truncate(open);
                }
            }
            match ch {
                '\r' => self.cr = true,
                '\n' if self.below.is_empty() => self.newline(),
                '\n' => self.line_down(true),
                '\t' => self.text.push_str("    "),
                '\u{1a}' => self.cursor_up(),
                '\u{19}' => {
                    if !self.below.is_empty() {
                        self.line_down(self.cr);
                    }
                }
                c if c.is_control() => {}
                c => self.text.push(c),
            }
        }
        drop(s);
        // Checked once per chunk, not per character: the open line is at most one chunk
        // past the cap before it is cut.
        self.cap_open_line();
        self.scratch = clean;
        if self.text.len() > LOG_CAP {
            self.trim();
        }
    }

    /// Cuts an open line longer than [`LINE_CAP`] into lines of at most that length (at a
    /// character boundary); the rest stays open.
    fn cap_open_line(&mut self) {
        loop {
            let open = *self.starts.last().unwrap_or(&0) as usize;
            if self.text.len() - open < LINE_CAP {
                return;
            }
            let mut at = open + LINE_CAP;
            while !self.text.is_char_boundary(at) {
                at -= 1;
            }
            self.text.insert(at, '\n');
            self.starts.push(at as u32 + 1);
            if !self.below.is_empty() {
                // A line above the last one grew past the cap: it changed.
                self.mark_rewritten(self.starts.len() - 2);
            }
            self.top = self
                .top
                .max((self.starts.len() + self.below.len()).saturating_sub(SCREEN));
        }
    }

    fn newline(&mut self) {
        self.text.push('\n');
        self.starts.push(self.text.len() as u32);
        self.top = self.top.max(self.starts.len().saturating_sub(SCREEN));
    }

    /// The cursor's line, from its start (the last line of `text`).
    fn cursor_line(&self) -> &str {
        let a = self.starts.last().map_or(0, |&s| s as usize);
        &self.text[a..]
    }

    /// The cursor leaves its line: if it is above the last line and its text changed since
    /// the cursor came, it was rewritten.
    fn depart(&mut self) {
        if let Some(was) = self.arrived.take()
            && was != self.cursor_line()
        {
            self.mark_rewritten(self.starts.len() - 1);
        }
    }

    fn mark_rewritten(&mut self, i: usize) {
        let abs = self.dropped_lines + i as u64;
        self.rewritten = Some(self.rewritten.map_or(abs, |r| r.min(abs)));
    }

    /// The cursor moves to the line below, which is kept (`below`). After a line feed (or
    /// a carriage return before the move) the next text rewrites it from its start (`cr`);
    /// after a plain cursor-down it continues at its end.
    fn line_down(&mut self, cr: bool) {
        self.depart();
        let Some(next) = self.below.pop_front() else {
            return;
        };
        self.text.push('\n');
        self.starts.push(self.text.len() as u32);
        self.text.push_str(&next);
        // The last line is the open line: what is written there is new, not a rewrite.
        self.arrived = (!self.below.is_empty()).then_some(next);
        self.cr = cr;
    }

    /// The cursor moves up a line: that line is rewritten from its start once text comes
    /// (as after a carriage return); the lines below it are kept until a redraw writes
    /// them. At the top of the screen the cursor stays where it is.
    fn cursor_up(&mut self) {
        if self.starts.len() <= self.top + 1 {
            self.cr = true;
            return;
        }
        self.depart();
        let open = *self.starts.last().unwrap_or(&0) as usize;
        let line = self.text[open..].to_owned();
        self.text.truncate(open.saturating_sub(1));
        self.starts.pop();
        self.below.push_front(line);
        self.arrived = Some(self.cursor_line().to_owned());
        self.reach = self.reach.max(self.below.len()).min(SCREEN);
        self.cr = true;
    }

    fn trim(&mut self) {
        let half = self.text.len() / 2;
        let k = self
            .starts
            .iter()
            .position(|&s| s as usize >= half)
            .unwrap_or(self.starts.len() - 1);
        let cut = self.starts[k];
        self.text.drain(..cut as usize);
        self.starts.drain(..k);
        for s in &mut self.starts {
            *s -= cut;
        }
        self.dropped_lines += k as u64;
        self.top = self.top.saturating_sub(k);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_across_chunks_without_ansi() {
        let mut l = LogBuf::new();
        assert_eq!(l.len(), 0);
        l.push(b"\x1b[32m[info]\x1b");
        l.push(b"[0m Running ");
        l.push(&"héllo".as_bytes()[..2]);
        l.push(&"héllo".as_bytes()[2..]);
        l.push(b"\r\nsecond\n");
        assert_eq!(l.len(), 2);
        assert_eq!(l.line(0), "[info] Running héllo");
        assert_eq!(l.line(1), "second");
        l.push(b"open");
        assert_eq!(l.len(), 3);
        assert_eq!(l.line(2), "open");
        // Lone CR rewrites the open line; OSC titles are dropped.
        l.push(b"\r50%\r100%\x1b]0;title\x07\n");
        assert_eq!(l.line(2), "100%");
        assert_eq!(l.len(), 3);
    }

    #[test]
    fn capped_with_dropped_lines_counted() {
        let mut l = LogBuf::new();
        let line = [b'x'; 1023];
        for _ in 0..(LOG_CAP / 1024 + 10) {
            l.push(&line);
            l.push(b"\n");
        }
        assert!(l.text().len() <= LOG_CAP);
        assert!(l.dropped_lines() > 0);
        assert_eq!(l.line(0).len(), 1023);
        assert_eq!(l.line(l.len() - 1).len(), 1023);
    }
}

#[cfg(test)]
mod hardening_m {
    use super::*;

    /// JB-31: a program that never ends its line (progress dots, a binary dump) stays
    /// within the cap instead of growing one line without bound.
    #[test]
    fn an_endless_line_stays_bounded() {
        let mut l = LogBuf::new();
        let chunk = [b'.'; 64 << 10];
        for _ in 0..(LOG_CAP / chunk.len() * 3) {
            l.push(&chunk);
        }
        assert!(l.text().len() <= LOG_CAP, "{} bytes kept", l.text().len());
        assert!(l.open_line().len() <= LINE_CAP);
    }

    /// JB-31: multi-line progress that moves the cursor up and redraws (`ESC [ n A`, erase
    /// line, column 1) leaves the last frame, not one copy per redraw.
    #[test]
    fn cursor_up_redraws_replace_their_lines() {
        let mut l = LogBuf::new();
        l.push(b"Compiling\n");
        for i in 0..1000 {
            if i > 0 {
                l.push(b"\x1b[2A");
            }
            l.push(format!("\x1b[2Kdep a {i}%\n\x1b[2Kdep b {i}%\n").as_bytes());
        }
        l.push(b"\x1b[1Gdone\n");
        assert_eq!(l.len(), 4, "{:?}", l.text());
        assert_eq!(l.line(0), "Compiling");
        assert_eq!(l.line(1), "dep a 999%");
        assert_eq!(l.line(2), "dep b 999%");
        assert_eq!(l.line(3), "done");
        // Moving up past the first line stops there; the lines below it stay (ADR 1161).
        l.push(b"\x1b[99Aagain\n");
        assert_eq!(l.line(0), "again");
        assert_eq!(l.line(1), "dep a 999%");
        assert_eq!(l.len(), 4);
        // A raw SUB byte in the output is dropped, not taken as a cursor move.
        l.push(b"\x1b[3Ba\x1ab\n");
        assert_eq!(l.line(4), "ab");

        // As in a terminal, the cursor stops at the top of the screen: lines further up
        // are never rewritten, however often a program moves up.
        let mut l = LogBuf::new();
        for i in 0..500 {
            l.push(format!("line {i}\n").as_bytes());
        }
        for _ in 0..5 {
            l.push(b"\x1b[1000A");
        }
        l.push(b"top\n");
        assert_eq!(l.line(0), "line 0");
        // The screen is the open line and the SCREEN - 1 lines above it.
        let top = 500 + 1 - SCREEN;
        assert_eq!(l.line(top), "top");
        assert_eq!(l.line(top - 1), format!("line {}", top - 1));
        assert_eq!(
            l.line(top + 1),
            format!("line {}", top + 1),
            "the lines below stay"
        );
        assert_eq!(l.len(), 500);
    }
}

#[cfg(test)]
mod hardening_o {
    use super::*;

    fn lines(l: &LogBuf) -> Vec<&str> {
        (0..l.len()).map(|i| l.line(i)).collect()
    }

    /// ADR 1161: a program that moves up to redraw a line and then down (`ESC [ n B`) to
    /// keep the lines below keeps them. On main they were dropped at the cursor-up.
    #[test]
    fn cursor_down_after_a_redraw_keeps_the_lines_below() {
        let mut l = LogBuf::new();
        l.push(b"Resolving\nfetch a ...\nfetch b ...\nfetch c ...\n");
        // Rewrite "fetch b" in place, then go back to the bottom, then go on.
        l.push(b"\x1b[2A\x1b[2Kfetch b done\r\x1b[2Bnext\n");
        assert_eq!(
            lines(&l),
            [
                "Resolving",
                "fetch a ...",
                "fetch b done",
                "fetch c ...",
                "next"
            ]
        );
        // Moving over lines with line feeds keeps them too (only written text replaces).
        l.push(b"\x1b[4A\x1b[2Kfetch a done\n\n\n\nlast\n");
        assert_eq!(
            lines(&l),
            [
                "Resolving",
                "fetch a done",
                "fetch b done",
                "fetch c ...",
                "next",
                "last"
            ]
        );
        // `ESC [ n E`: down to column 1, so the text there replaces the line.
        l.push(b"\x1b[2A\x1b[1Enew last\n");
        assert_eq!(
            lines(&l),
            [
                "Resolving",
                "fetch a done",
                "fetch b done",
                "fetch c ...",
                "next",
                "new last"
            ]
        );
        // Down from the last line does nothing.
        l.push(b"\x1b[5Bend\n");
        assert_eq!(l.line(6), "end");
        assert_eq!(l.len(), 7);
        // Split across chunks.
        l.push(b"\x1b[");
        l.push(b"2A\x1b[2Kx\x1b[");
        l.push(b"2B\n");
        assert_eq!(l.line(5), "x");
        assert_eq!(l.line(6), "end");
    }

    /// ADR 1161: the readable view takes only settled lines. Without a cursor-up every
    /// complete line is settled at once (no delay for ordinary output); after one, the
    /// lines a redraw can still reach wait, and a line taken before it was rewritten is
    /// reported so the view takes its final text.
    #[test]
    fn settled_lines_wait_only_for_redraws() {
        let mut l = LogBuf::new();
        l.push(b"a\nb\nc");
        assert_eq!(l.settled(), 2);
        assert_eq!(l.take_rewritten(), None);
        l.push(b"\n");
        assert_eq!(l.settled(), 3);
        // A two-line progress display: its first frame was taken; later frames wait.
        l.push(b"0%\n0%\n");
        assert_eq!(l.settled(), 5);
        for i in 1..=100 {
            l.push(format!("\x1b[2A\x1b[2K{i}%\n\x1b[2K{i}%\n").as_bytes());
        }
        assert_eq!(l.settled(), 3, "the two progress lines wait");
        assert_eq!(l.take_rewritten(), Some(3));
        assert_eq!(l.take_rewritten(), None);
        l.push(b"done\n");
        assert_eq!(l.settled(), 4);
        assert_eq!(l.line(3), "100%");
        // Unchanged lines moved over are not reported.
        l.push(b"\x1b[3A\x1b[3B");
        assert_eq!(l.take_rewritten(), None);
        // The output ended: everything complete is settled.
        l.settle();
        assert_eq!(l.settled(), l.complete());
    }

    /// The cursor-up rule of ADR 1142 still bounds memory: however often a program moves
    /// up and down, the lines kept below stay within the screen.
    #[test]
    fn lines_kept_below_stay_within_the_screen() {
        let mut l = LogBuf::new();
        for i in 0..300 {
            l.push(format!("line {i}\n").as_bytes());
        }
        for _ in 0..1000 {
            l.push(b"\x1b[1000A\x1b[2Kx\x1b[1000B");
        }
        assert!(l.below.len() < SCREEN);
        assert_eq!(l.len(), 300);
        assert_eq!(l.line(300 + 1 - SCREEN), "x");
    }
}
