//! The terminal screen (ADR 0410): alacritty_terminal's `Term` driven by vte's ANSI
//! processor, and a [`Frame`] the UI draws from.
//!
//! [`Emu::feed`] parses program output (on the PTY reader thread). [`Emu::snapshot`] copies
//! what changed into a [`Frame`] (on the UI thread, under the session's lock): only the
//! rows the terminal reports as damaged are rebuilt, a rebuilt row that came out identical
//! keeps its [`Row::hash`], and every row carries a content hash so the UI can reuse a
//! shaped line wherever that content moved (scrolling). The frame's buffers are reused, so a
//! snapshot allocates nothing once the rows have grown to the screen's width.
//!
//! Scrollback is bounded ([`Emu::new`]'s `scrollback`, [`DEFAULT_SCROLLBACK`] rows). Once
//! the history is full, every line feed drops the oldest line; [`Frame::dropped`] counts
//! the line feeds parsed while it was full (exact for streaming output, where the cursor
//! sits on the last row), so the UI can say that older output is gone (G10).

use std::ops::Range;
use std::sync::mpsc;
use std::time::Instant;

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::term::{Config, Osc52, Term, TermDamage, TermMode};
use alacritty_terminal::vte::ansi::{
    self, CursorShape as ACursorShape, NamedColor, Processor, Rgb as ARgb, StdSyncHandler,
};

/// Rows kept above the screen by default (G10: bounded).
pub const DEFAULT_SCROLLBACK: usize = 10_000;

/// A screen size in cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    /// Rows (lines on screen), at least 1.
    pub rows: u16,
    /// Columns, at least 2.
    pub cols: u16,
}

impl Size {
    /// `rows` × `cols`, clamped to at least 1 × 2.
    pub fn new(rows: u16, cols: u16) -> Size {
        Size {
            rows: rows.max(1),
            cols: cols.max(2),
        }
    }
}

impl Default for Size {
    fn default() -> Self {
        Size { rows: 24, cols: 80 }
    }
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows as usize
    }

    fn screen_lines(&self) -> usize {
        self.rows as usize
    }

    fn columns(&self) -> usize {
        self.cols as usize
    }
}

/// A cell colour, resolved against the colours the program set (OSC 4/10/11).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Color {
    /// The theme's foreground.
    #[default]
    Foreground,
    /// The theme's background.
    Background,
    /// One of the 256 indexed colours (0–15: the theme's ANSI palette).
    Indexed(u8),
    /// A true colour.
    Rgb(u8, u8, u8),
}

/// Text attributes ([`Style::flags`]).
pub mod attr {
    /// Bold.
    pub const BOLD: u16 = 1;
    /// Italic.
    pub const ITALIC: u16 = 1 << 1;
    /// Single underline (also dotted and dashed).
    pub const UNDERLINE: u16 = 1 << 2;
    /// Double underline.
    pub const DOUBLE_UNDERLINE: u16 = 1 << 3;
    /// Curly underline.
    pub const UNDERCURL: u16 = 1 << 4;
    /// Strike-through.
    pub const STRIKE: u16 = 1 << 5;
    /// Faint (drawn with reduced opacity).
    pub const DIM: u16 = 1 << 6;
}

/// How a run of cells is drawn. Reverse video is already applied (fg and bg swapped).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Style {
    /// Text colour.
    pub fg: Color,
    /// Background colour.
    pub bg: Color,
    /// [`attr`] bits.
    pub flags: u16,
}

/// A run of cells with one style.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run {
    /// Byte range in [`Row::text`].
    pub start: u32,
    /// End of the byte range (exclusive).
    pub end: u32,
    /// First cell.
    pub col: u16,
    /// Number of cells.
    pub cols: u16,
    /// Style.
    pub style: Style,
}

/// One visible row.
///
/// Every cell is one character of `text` (followed by its zero-width characters): a wide
/// character is followed by a space for its second cell, so column `n` is the `n`th
/// character that has a width. Trailing blank cells with the default background are left
/// out. `runs` cover `text` exactly.
#[derive(Clone, Debug, Default)]
pub struct Row {
    /// The row's characters.
    pub text: String,
    /// Style runs over `text`.
    pub runs: Vec<Run>,
    /// Hash of `text` and `runs` (stable across frames and rows for equal content).
    pub hash: u64,
    /// The row continues on the next one (soft wrap).
    pub wrapped: bool,
    ascii: bool,
}

impl Row {
    /// The byte offset in `text` where cell `col` starts (`text.len()` past the end).
    pub fn col_to_byte(&self, col: u16) -> usize {
        if self.ascii {
            return (col as usize).min(self.text.len());
        }
        let mut c = 0u16;
        for (i, ch) in self.text.char_indices() {
            if !starts_cell(i, ch) {
                continue;
            }
            if c == col {
                return i;
            }
            c += 1;
        }
        self.text.len()
    }

    /// The cell that byte `byte` of `text` is in (the number of cells past the end).
    pub fn byte_to_col(&self, byte: usize) -> u16 {
        if self.ascii {
            return byte.min(u16::MAX as usize) as u16;
        }
        let mut cells = 0u16;
        for (i, ch) in self.text.char_indices() {
            if starts_cell(i, ch) {
                if i > byte {
                    return cells - 1;
                }
                cells += 1;
            }
        }
        if byte >= self.text.len() {
            cells
        } else {
            cells.saturating_sub(1)
        }
    }

    fn clear(&mut self) {
        self.text.clear();
        self.runs.clear();
        self.hash = 0;
        self.wrapped = false;
        self.ascii = true;
    }
}

/// The cursor's shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorShape {
    /// A filled cell.
    Block,
    /// A line under the cell.
    Underline,
    /// A bar before the cell.
    Beam,
    /// An outlined cell.
    HollowBlock,
}

/// Where the cursor is drawn (viewport coordinates).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    /// Row in the viewport.
    pub row: u16,
    /// Column.
    pub col: u16,
    /// Shape.
    pub shape: CursorShape,
    /// It covers a wide character (two cells).
    pub wide: bool,
}

/// A selection in viewport coordinates: from `start` to `end` inclusive, `(row, col)`.
/// Rows outside the viewport are clamped to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SelRange {
    /// First cell.
    pub start: (u16, u16),
    /// Last cell (inclusive).
    pub end: (u16, u16),
    /// A rectangle (Alt+drag) rather than a stream of text.
    pub block: bool,
}

/// Terminal modes the UI needs for input.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modes {
    /// Cursor keys send `ESC O x` (DECCKM).
    pub app_cursor: bool,
    /// Pastes are wrapped in `ESC [200~ … ESC [201~`.
    pub bracketed_paste: bool,
    /// The alternate screen is shown (full-screen programs).
    pub alt_screen: bool,
    /// The program wants mouse button presses and releases (1000).
    pub mouse_click: bool,
    /// … and motion while a button is held (1002).
    pub mouse_drag: bool,
    /// … and all motion (1003).
    pub mouse_motion: bool,
    /// Mouse reports in SGR form (1006).
    pub mouse_sgr: bool,
    /// Wheel sends cursor keys on the alternate screen (1007).
    pub alternate_scroll: bool,
    /// Focus in/out reports (1004).
    pub focus_reports: bool,
}

impl Modes {
    /// Any mouse reporting mode is on.
    pub fn mouse(&self) -> bool {
        self.mouse_click || self.mouse_drag || self.mouse_motion
    }
}

/// How a mouse selection grows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectKind {
    /// Character by character (drag).
    Simple,
    /// Whole words (double click).
    Word,
    /// Whole lines (triple click).
    Line,
    /// A rectangle (Alt+drag).
    Block,
}

/// What the UI draws: the visible rows and their decorations.
#[derive(Debug, Default)]
pub struct Frame {
    /// Screen size.
    pub size: Size,
    /// Visible rows, top to bottom (`size.rows` of them).
    pub rows: Vec<Row>,
    /// The cursor, when visible and on screen.
    pub cursor: Option<Cursor>,
    /// The selection, if any part of it is on screen.
    pub selection: Option<SelRange>,
    /// Rows scrolled back from the live screen (0: live).
    pub display_offset: usize,
    /// Rows in the history.
    pub history: usize,
    /// The history's limit.
    pub scrollback: usize,
    /// Line feeds parsed while the history was full (lines dropped, see the module docs).
    pub dropped: u64,
    /// The alternate screen is shown.
    pub alt_screen: bool,
    /// Bumped by every snapshot that changed something.
    pub stamp: u64,
    scratch: Row,
}

impl Frame {
    /// The history is full: older lines have been dropped.
    pub fn truncated(&self) -> bool {
        self.dropped > 0
    }
}

/// The colours the terminal reports to programs that ask (OSC 4/10/11/12 queries), set
/// from the UI's theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    /// ANSI colours 0–15 as `0xRRGGBB`.
    pub ansi: [u32; 16],
    /// Default foreground.
    pub fg: u32,
    /// Default background.
    pub bg: u32,
}

impl Default for Palette {
    fn default() -> Self {
        Palette {
            ansi: [
                0x000000, 0xcd0000, 0x00cd00, 0xcdcd00, 0x0000ee, 0xcd00cd, 0x00cdcd, 0xe5e5e5,
                0x7f7f7f, 0xff0000, 0x00ff00, 0xffff00, 0x5c5cff, 0xff00ff, 0x00ffff, 0xffffff,
            ],
            fg: 0xd0d0d0,
            bg: 0x1e1e1e,
        }
    }
}

impl Palette {
    /// `0xRRGGBB` of indexed colour `i` (the xterm 256-colour table above 15).
    pub fn indexed(&self, i: u8) -> u32 {
        match i {
            0..=15 => self.ansi[i as usize],
            16..=231 => {
                let n = i - 16;
                let c = |x: u8| if x == 0 { 0 } else { 55 + 40 * x as u32 };
                (c(n / 36) << 16) | (c((n / 6) % 6) << 8) | c(n % 6)
            }
            _ => {
                let g = 8 + 10 * (i - 232) as u32;
                (g << 16) | (g << 8) | g
            }
        }
    }
}

/// Receives the terminal's events while parsing (replies, title, clipboard).
#[derive(Clone)]
pub struct Listener(mpsc::Sender<Event>);

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        let _ = self.0.send(event);
    }
}

/// The emulated terminal. See the module docs.
pub struct Emu {
    term: Term<Listener>,
    parser: Processor<StdSyncHandler>,
    events: mpsc::Receiver<Event>,
    size: Size,
    scrollback: usize,
    replies: Vec<u8>,
    title: Option<String>,
    title_changed: bool,
    clipboard: Option<String>,
    bell: bool,
    palette: Palette,
    cell_px: (u16, u16),
    dropped: u64,
    bytes: u64,
    /// Lines (viewport rows) to rebuild, collected from the damage.
    damaged: Vec<u16>,
    stamp: u64,
}

impl Emu {
    /// A blank screen of `size` keeping `scrollback` rows of history.
    pub fn new(size: Size, scrollback: usize) -> Emu {
        let size = Size::new(size.rows, size.cols);
        let (tx, rx) = mpsc::channel();
        let config = Config {
            scrolling_history: scrollback,
            // Programs may copy to the clipboard (OSC 52) but never read it.
            osc52: Osc52::OnlyCopy,
            ..Config::default()
        };
        Emu {
            term: Term::new(config, &size, Listener(tx)),
            parser: Processor::new(),
            events: rx,
            size,
            scrollback,
            replies: Vec::new(),
            title: None,
            title_changed: false,
            clipboard: None,
            bell: false,
            palette: Palette::default(),
            cell_px: (8, 16),
            dropped: 0,
            bytes: 0,
            damaged: Vec::new(),
            stamp: 1,
        }
    }

    /// Parses program output.
    pub fn feed(&mut self, bytes: &[u8]) {
        if !self.term.mode().contains(TermMode::ALT_SCREEN)
            && self.term.grid().history_size() >= self.scrollback
        {
            self.dropped += bytes.iter().filter(|b| **b == b'\n').count() as u64;
        }
        self.parser.advance(&mut self.term, bytes);
        self.bytes += bytes.len() as u64;
        self.drain_events();
    }

    /// Bytes parsed so far.
    pub fn bytes_fed(&self) -> u64 {
        self.bytes
    }

    /// When a synchronized update (mode 2026) must be ended even if the program never ends
    /// it; call [`flush_sync`](Self::flush_sync) then.
    pub fn sync_deadline(&self) -> Option<Instant> {
        self.parser.sync_timeout().sync_timeout()
    }

    /// Ends a pending synchronized update (its deadline passed).
    pub fn flush_sync(&mut self) {
        if self.sync_deadline().is_some() {
            self.parser.stop_sync(&mut self.term);
            self.drain_events();
        }
    }

    fn drain_events(&mut self) {
        while let Ok(ev) = self.events.try_recv() {
            match ev {
                Event::PtyWrite(s) => self.replies.extend_from_slice(s.as_bytes()),
                Event::Title(t) => {
                    self.title = Some(t);
                    self.title_changed = true;
                }
                Event::ResetTitle => {
                    self.title = None;
                    self.title_changed = true;
                }
                Event::ClipboardStore(_, s) => self.clipboard = Some(s),
                Event::ColorRequest(i, f) => {
                    let v = match i {
                        0..=255 => self.palette.indexed(i as u8),
                        256 | 258 | 267 => self.palette.fg,
                        _ => self.palette.bg,
                    };
                    let rgb = ARgb {
                        r: (v >> 16) as u8,
                        g: (v >> 8) as u8,
                        b: v as u8,
                    };
                    self.replies.extend_from_slice(f(rgb).as_bytes());
                }
                Event::TextAreaSizeRequest(f) => {
                    let ws = WindowSize {
                        num_lines: self.size.rows,
                        num_cols: self.size.cols,
                        cell_width: self.cell_px.0,
                        cell_height: self.cell_px.1,
                    };
                    self.replies.extend_from_slice(f(ws).as_bytes());
                }
                Event::Bell => self.bell = true,
                _ => {}
            }
        }
    }

    /// Moves the answers the program asked for (cursor position, device attributes, colour
    /// queries) into `out`, to be written back to the PTY.
    pub fn take_replies(&mut self, out: &mut Vec<u8>) {
        out.append(&mut self.replies);
    }

    /// The window title the program set, if it changed since the last call
    /// (`Some(None)`: reset).
    pub fn take_title(&mut self) -> Option<Option<String>> {
        if !self.title_changed {
            return None;
        }
        self.title_changed = false;
        Some(self.title.clone())
    }

    /// The current title (OSC 0/2), if any.
    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    /// Text the program copied to the clipboard (OSC 52), if any since the last call.
    pub fn take_clipboard(&mut self) -> Option<String> {
        self.clipboard.take()
    }

    /// True once if the program rang the bell since the last call.
    pub fn take_bell(&mut self) -> bool {
        std::mem::take(&mut self.bell)
    }

    /// Sets the colours reported to programs.
    pub fn set_palette(&mut self, p: Palette) {
        self.palette = p;
    }

    /// Sets the cell size in pixels (reported by `CSI 14 t`/`16 t`).
    pub fn set_cell_px(&mut self, w: u16, h: u16) {
        self.cell_px = (w.max(1), h.max(1));
    }

    /// Changes the screen size (reflowing the primary screen). The PTY is resized by the
    /// caller.
    pub fn resize(&mut self, size: Size) {
        let size = Size::new(size.rows, size.cols);
        if size == self.size {
            return;
        }
        self.size = size;
        self.term.resize(size);
    }

    /// The screen size.
    pub fn size(&self) -> Size {
        self.size
    }

    /// Modes the program set that affect input.
    pub fn modes(&self) -> Modes {
        let m = *self.term.mode();
        Modes {
            app_cursor: m.contains(TermMode::APP_CURSOR),
            bracketed_paste: m.contains(TermMode::BRACKETED_PASTE),
            alt_screen: m.contains(TermMode::ALT_SCREEN),
            mouse_click: m.contains(TermMode::MOUSE_REPORT_CLICK),
            mouse_drag: m.contains(TermMode::MOUSE_DRAG),
            mouse_motion: m.contains(TermMode::MOUSE_MOTION),
            mouse_sgr: m.contains(TermMode::SGR_MOUSE),
            alternate_scroll: m.contains(TermMode::ALTERNATE_SCROLL),
            focus_reports: m.contains(TermMode::FOCUS_IN_OUT),
        }
    }

    /// Scrolls the view `lines` rows into the history (negative: towards the live screen);
    /// clamped.
    pub fn scroll(&mut self, lines: i32) {
        self.term.scroll_display(Scroll::Delta(lines));
    }

    /// One screen up (`up`) or down.
    pub fn scroll_page(&mut self, up: bool) {
        self.term
            .scroll_display(if up { Scroll::PageUp } else { Scroll::PageDown });
    }

    /// To the oldest retained row.
    pub fn scroll_to_top(&mut self) {
        self.term.scroll_display(Scroll::Top);
    }

    /// Back to the live screen (typing does this).
    pub fn scroll_to_bottom(&mut self) {
        if self.term.grid().display_offset() != 0 {
            self.term.scroll_display(Scroll::Bottom);
        }
    }

    /// Rows scrolled back from the live screen.
    pub fn display_offset(&self) -> usize {
        self.term.grid().display_offset()
    }

    fn point(&self, row: u16, col: u16) -> Point {
        let off = self.term.grid().display_offset() as i32;
        let row = row.min(self.size.rows - 1) as i32;
        let col = col.min(self.size.cols - 1) as usize;
        Point::new(Line(row - off), Column(col))
    }

    /// Starts a selection at viewport cell `(row, col)`; `right` is true when the pointer is
    /// in the cell's right half.
    pub fn select_start(&mut self, row: u16, col: u16, right: bool, kind: SelectKind) {
        let ty = match kind {
            SelectKind::Simple => SelectionType::Simple,
            SelectKind::Word => SelectionType::Semantic,
            SelectKind::Line => SelectionType::Lines,
            SelectKind::Block => SelectionType::Block,
        };
        let side = if right { Side::Right } else { Side::Left };
        self.term.selection = Some(Selection::new(ty, self.point(row, col), side));
    }

    /// Extends the selection to viewport cell `(row, col)`.
    pub fn select_update(&mut self, row: u16, col: u16, right: bool) {
        let p = self.point(row, col);
        let side = if right { Side::Right } else { Side::Left };
        if let Some(s) = self.term.selection.as_mut() {
            s.update(p, side);
        }
    }

    /// Selects everything retained (history and screen).
    pub fn select_all(&mut self) {
        let top = Point::new(self.term.topmost_line(), Column(0));
        let mut s = Selection::new(SelectionType::Simple, top, Side::Left);
        s.update(
            Point::new(self.term.bottommost_line(), self.term.last_column()),
            Side::Right,
        );
        self.term.selection = Some(s);
    }

    /// Everything retained (history and screen) as text, soft-wrapped rows joined; the
    /// selection is left alone (Open Last Error in Readable View, O-01).
    pub fn all_text(&self) -> String {
        let top = Point::new(self.term.topmost_line(), Column(0));
        let bottom = Point::new(self.term.bottommost_line(), self.term.last_column());
        self.term.bounds_to_string(top, bottom)
    }

    /// Removes the selection.
    pub fn select_clear(&mut self) {
        self.term.selection = None;
    }

    /// True if text is selected.
    pub fn has_selection(&self) -> bool {
        self.term.selection.as_ref().is_some_and(|s| !s.is_empty())
    }

    /// The selected text (soft-wrapped rows joined, trailing blanks dropped).
    pub fn selection_text(&self) -> Option<String> {
        if !self.has_selection() {
            return None;
        }
        self.term.selection_to_string().filter(|s| !s.is_empty())
    }

    /// The text of viewport row `row` (for tests and link lookups).
    pub fn row_text(&self, row: u16) -> String {
        let mut r = Row::default();
        self.build_row(row, &mut r);
        r.text
    }

    /// The text of the row the cursor is on in the live screen (not the scrolled view),
    /// trailing blanks dropped, and the cursor's column: what an IEx prompt check reads
    /// (C-10, `ide_mix::reload::prompt_state`).
    pub fn cursor_line(&self) -> (String, u16) {
        let grid = self.term.grid();
        let p = grid.cursor.point;
        let row = &grid[p.line];
        let mut s = String::new();
        for c in 0..grid.columns() {
            let cell: &Cell = &row[Column(c)];
            if cell
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            {
                continue;
            }
            s.push(if cell.c == '\t' { ' ' } else { cell.c });
        }
        let len = s.trim_end().len();
        s.truncate(len);
        (s, p.column.0.min(u16::MAX as usize) as u16)
    }

    /// Copies what changed since the last snapshot into `frame`. Returns true if anything
    /// visible changed.
    pub fn snapshot(&mut self, frame: &mut Frame) -> bool {
        let rows = self.size.rows as usize;
        let mut full = frame.rows.len() != rows || frame.size != self.size;
        self.damaged.clear();
        match self.term.damage() {
            TermDamage::Full => full = true,
            TermDamage::Partial(it) => {
                for d in it {
                    if d.line < rows {
                        self.damaged.push(d.line as u16);
                    }
                }
            }
        }
        self.term.reset_damage();
        let offset = self.term.grid().display_offset();
        if offset != frame.display_offset {
            full = true;
        }
        let mut changed = full;
        if full {
            frame.rows.resize_with(rows, Row::default);
            frame.size = self.size;
        }
        let mut scratch = std::mem::take(&mut frame.scratch);
        let n = if full { rows } else { self.damaged.len() };
        for i in 0..n {
            let r = if full { i as u16 } else { self.damaged[i] };
            self.build_row(r, &mut scratch);
            let old = &mut frame.rows[r as usize];
            if old.hash != scratch.hash
                || old.text != scratch.text
                || old.wrapped != scratch.wrapped
            {
                std::mem::swap(old, &mut scratch);
                changed = true;
            }
        }
        frame.scratch = scratch;

        let content = self.term.renderable_content();
        let cursor = cursor_of(&content.cursor, offset, self.size, &self.term);
        let selection = content
            .selection
            .and_then(|s| viewport_range(s.start, s.end, s.is_block, offset, self.size));
        if cursor != frame.cursor || selection != frame.selection {
            changed = true;
        }
        frame.cursor = cursor;
        frame.selection = selection;
        let history = self.term.grid().history_size();
        let alt = self.term.mode().contains(TermMode::ALT_SCREEN);
        if history != frame.history || self.dropped != frame.dropped || alt != frame.alt_screen {
            changed = true;
        }
        frame.display_offset = offset;
        frame.history = history;
        frame.scrollback = self.scrollback;
        frame.dropped = self.dropped;
        frame.alt_screen = alt;
        if changed {
            self.stamp += 1;
            frame.stamp = self.stamp;
        }
        changed
    }

    /// Rebuilds viewport row `r` into `out`.
    fn build_row(&self, r: u16, out: &mut Row) {
        out.clear();
        let grid = self.term.grid();
        let offset = grid.display_offset() as i32;
        let line = Line(r as i32 - offset);
        let cols = grid.columns();
        let row = &grid[line];
        let colors = self.term.colors();
        // Text length and run count up to the last cell that must be drawn.
        let mut keep = (0usize, 0usize);
        let mut prev: Option<(Flags, ansi::Color, ansi::Color, Style)> = None;
        for c in 0..cols {
            let cell: &Cell = &row[Column(c)];
            let start = out.text.len() as u32;
            let style = match prev {
                Some((f, fg, bg, s)) if f == cell.flags && fg == cell.fg && bg == cell.bg => s,
                _ => {
                    let s = style_of(cell, colors);
                    prev = Some((cell.flags, cell.fg, cell.bg, s));
                    s
                }
            };
            let spacer = cell
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER);
            let ch = if spacer || cell.flags.contains(Flags::HIDDEN) || cell.c == '\t' {
                ' '
            } else {
                cell.c
            };
            out.text.push(ch);
            if !ch.is_ascii() {
                out.ascii = false;
            }
            if let Some(zw) = cell.zerowidth() {
                for z in zw {
                    out.text.push(*z);
                }
                out.ascii = false;
            }
            let end = out.text.len() as u32;
            match out.runs.last_mut() {
                Some(run) if run.style == style && run.end == start => {
                    run.end = end;
                    run.cols += 1;
                }
                _ => out.runs.push(Run {
                    start,
                    end,
                    col: c as u16,
                    cols: 1,
                    style,
                }),
            }
            let visible = ch != ' '
                || style.bg != Color::Background
                || style.flags & (attr::UNDERLINE | attr::DOUBLE_UNDERLINE | attr::STRIKE) != 0;
            if visible {
                keep = (out.text.len(), out.runs.len());
            }
        }
        out.text.truncate(keep.0);
        out.runs.truncate(keep.1);
        if let Some(last) = out.runs.last_mut()
            && last.end as usize > keep.0
        {
            let cut = last.end - keep.0 as u32;
            last.end = keep.0 as u32;
            last.cols = last.cols.saturating_sub(cut as u16);
        }
        out.wrapped = cols > 0 && row[Column(cols - 1)].flags.contains(Flags::WRAPLINE);
        out.hash = row_hash(out);
    }
}

fn cursor_of(
    c: &alacritty_terminal::term::RenderableCursor,
    offset: usize,
    size: Size,
    term: &Term<Listener>,
) -> Option<Cursor> {
    let shape = match c.shape {
        ACursorShape::Hidden => return None,
        ACursorShape::Block => CursorShape::Block,
        ACursorShape::Underline => CursorShape::Underline,
        ACursorShape::Beam => CursorShape::Beam,
        ACursorShape::HollowBlock => CursorShape::HollowBlock,
    };
    let row = c.point.line.0 + offset as i32;
    if row < 0 || row >= size.rows as i32 {
        return None;
    }
    let wide = term.grid()[c.point].flags.contains(Flags::WIDE_CHAR);
    Some(Cursor {
        row: row as u16,
        col: c.point.column.0.min(size.cols as usize - 1) as u16,
        shape,
        wide,
    })
}

fn viewport_range(
    start: Point,
    end: Point,
    block: bool,
    offset: usize,
    size: Size,
) -> Option<SelRange> {
    let off = offset as i32;
    let (sr, er) = (start.line.0 + off, end.line.0 + off);
    let last = size.rows as i32 - 1;
    if er < 0 || sr > last {
        return None;
    }
    let (start, end) = (
        if sr < 0 {
            (0, if block { start.column.0 as u16 } else { 0 })
        } else {
            (sr as u16, start.column.0 as u16)
        },
        if er > last {
            (
                last as u16,
                if block {
                    end.column.0 as u16
                } else {
                    size.cols - 1
                },
            )
        } else {
            (er as u16, end.column.0 as u16)
        },
    );
    Some(SelRange { start, end, block })
}

fn color_of(c: ansi::Color, colors: &Colors, flags: &mut u16) -> Color {
    let rgb = |v: ARgb| Color::Rgb(v.r, v.g, v.b);
    match c {
        ansi::Color::Spec(v) => rgb(v),
        ansi::Color::Indexed(i) => colors[i as usize].map_or(Color::Indexed(i), rgb),
        ansi::Color::Named(n) => {
            let i = n as usize;
            match n {
                NamedColor::Foreground | NamedColor::BrightForeground | NamedColor::Cursor => {
                    colors[NamedColor::Foreground].map_or(Color::Foreground, rgb)
                }
                NamedColor::Background => {
                    colors[NamedColor::Background].map_or(Color::Background, rgb)
                }
                NamedColor::DimForeground => {
                    *flags |= attr::DIM;
                    colors[NamedColor::Foreground].map_or(Color::Foreground, rgb)
                }
                _ if i < 16 => colors[i].map_or(Color::Indexed(i as u8), rgb),
                // DimBlack..DimWhite (259..=266).
                _ => {
                    *flags |= attr::DIM;
                    let base = i.saturating_sub(NamedColor::DimBlack as usize).min(7);
                    colors[base].map_or(Color::Indexed(base as u8), rgb)
                }
            }
        }
    }
}

fn style_of(cell: &Cell, colors: &Colors) -> Style {
    let f = cell.flags;
    let mut flags = 0u16;
    if f.contains(Flags::BOLD) {
        flags |= attr::BOLD;
    }
    if f.contains(Flags::ITALIC) {
        flags |= attr::ITALIC;
    }
    if f.intersects(Flags::UNDERLINE | Flags::DOTTED_UNDERLINE | Flags::DASHED_UNDERLINE) {
        flags |= attr::UNDERLINE;
    }
    if f.contains(Flags::DOUBLE_UNDERLINE) {
        flags |= attr::DOUBLE_UNDERLINE;
    }
    if f.contains(Flags::UNDERCURL) {
        flags |= attr::UNDERCURL;
    }
    if f.contains(Flags::STRIKEOUT) {
        flags |= attr::STRIKE;
    }
    if f.contains(Flags::DIM) {
        flags |= attr::DIM;
    }
    let mut fg = color_of(cell.fg, colors, &mut flags);
    let mut bg_flags = 0;
    let mut bg = color_of(cell.bg, colors, &mut bg_flags);
    if f.contains(Flags::INVERSE) {
        std::mem::swap(&mut fg, &mut bg);
    }
    Style { fg, bg, flags }
}

/// True if the character at byte `i` starts a cell (zero-width characters join the cell
/// before them).
fn starts_cell(i: usize, ch: char) -> bool {
    i == 0 || unicode_width::UnicodeWidthChar::width(ch) != Some(0)
}

/// FNV-1a over the row's text and runs.
fn row_hash(r: &Row) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |b: u64| {
        h ^= b;
        h = h.wrapping_mul(0x0100_0000_01b3);
    };
    for chunk in r.text.as_bytes().chunks(8) {
        let mut v = [0u8; 8];
        v[..chunk.len()].copy_from_slice(chunk);
        mix(u64::from_le_bytes(v));
    }
    mix(r.text.len() as u64);
    for run in &r.runs {
        mix(((run.start as u64) << 32) | run.end as u64);
        mix(color_bits(run.style.fg)
            ^ (color_bits(run.style.bg) << 26)
            ^ ((run.style.flags as u64) << 52));
    }
    mix(u64::from(r.wrapped));
    h
}

fn color_bits(c: Color) -> u64 {
    match c {
        Color::Foreground => 1 << 24,
        Color::Background => 2 << 24,
        Color::Indexed(i) => (3 << 24) | i as u64,
        Color::Rgb(r, g, b) => ((r as u64) << 16) | ((g as u64) << 8) | b as u64,
    }
}

/// Byte range of a run (for callers that index `Row::text`).
pub fn run_range(r: &Run) -> Range<usize> {
    r.start as usize..r.end as usize
}
