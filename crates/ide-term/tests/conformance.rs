//! Emulator conformance (ADR 0410): captured sessions of real programs (`tests/captures/`,
//! recorded with `examples/capture.rs` at 24 × 80 with `TERM=xterm-256color`) and
//! hand-written escape sequences, replayed into [`Emu`] and checked on its [`Frame`].

use ide_term::emu::{Color, CursorShape, Emu, Frame, SelectKind, Size, attr};

fn emu(rows: u16, cols: u16) -> Emu {
    Emu::new(Size::new(rows, cols), 1000)
}

fn frame(e: &mut Emu) -> Frame {
    let mut f = Frame::default();
    e.snapshot(&mut f);
    f
}

fn screen(f: &Frame) -> Vec<String> {
    f.rows.iter().map(|r| r.text.clone()).collect()
}

fn capture(name: &str) -> Vec<u8> {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/captures")
        .join(name);
    std::fs::read(p).unwrap()
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn rfind(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).rposition(|w| w == needle)
}

#[test]
fn vim_uses_the_alternate_screen_and_restores_the_primary() {
    let bytes = capture("vim.bin");
    let mut e = emu(24, 80);
    e.feed(b"$ vim sample.ex\r\n");
    // Up to `:q!` (vim resets its modes on the way out).
    let leave = find(&bytes, b":q!").expect("the quit command is echoed");
    assert!(rfind(&bytes, b"\x1b[?1049l").unwrap() > leave);
    e.feed(&bytes[..leave]);
    let f = frame(&mut e);
    let s = screen(&f);
    assert!(f.alt_screen, "{s:#?}");
    assert!(e.modes().alt_screen && e.modes().bracketed_paste && e.modes().focus_reports);
    // `:set number`: line numbers, the file, `~` past the end.
    assert!(s[0].contains("1 defmodule Sample do"), "{s:#?}");
    assert!(
        s[7].contains("8   def sum(list), do: Enum.reduce(list, 0, &+/2)"),
        "{s:#?}"
    );
    assert!(s[9].starts_with('~'), "{s:#?}");
    // The `~` rows are coloured (vim's NonText, colour 12 / 94m).
    assert_ne!(f.rows[9].runs[0].style.fg, Color::Foreground);
    // vim hid the cursor (`ESC [?25l`) to draw its command line.
    assert_eq!(f.cursor, None);
    e.feed(&bytes[leave..]);
    let f = frame(&mut e);
    assert!(!f.alt_screen);
    assert_eq!(screen(&f)[0], "$ vim sample.ex", "primary screen restored");
    assert!(!e.modes().bracketed_paste, "vim turned bracketed paste off");
}

#[test]
fn htop_draws_a_full_screen_with_colours_and_mouse_mode() {
    let bytes = capture("htop.bin");
    let mut e = emu(24, 80);
    let leave = rfind(&bytes, b"\x1b[?1006;1000l").unwrap();
    e.feed(&bytes[..leave]);
    let f = frame(&mut e);
    let s = screen(&f);
    assert!(f.alt_screen);
    assert!(
        e.modes().mouse_click && e.modes().mouse_sgr,
        "htop asks for SGR mouse"
    );
    assert!(s.iter().any(|l| l.contains("PID")), "{s:#?}");
    assert!(s.iter().any(|l| l.contains("Load average")), "{s:#?}");
    // Indexed colours survive: some run is cyan (36m → 6).
    assert!(
        f.rows
            .iter()
            .flat_map(|r| &r.runs)
            .any(|r| r.style.fg == Color::Indexed(6))
    );
    // A row with a full-width background (htop's header bar).
    assert!(
        f.rows
            .iter()
            .any(|r| r.runs.iter().any(|run| run.style.bg != Color::Background)),
        "{s:#?}"
    );
    e.feed(&bytes[leave..]);
    assert!(!e.modes().alt_screen && !e.modes().mouse_click);
}

#[test]
fn less_pages_and_quits() {
    let bytes = capture("less.bin");
    let mut e = emu(24, 80);
    let leave = rfind(&bytes, b"\x1b[?1l").unwrap();
    e.feed(&bytes[..leave]);
    let s = screen(&frame(&mut e));
    assert!(e.modes().alt_screen);
    // After one page (space), lines 24.. are shown.
    assert!(s.iter().any(|l| l == "line 46"), "{s:#?}");
    assert!(e.modes().app_cursor, "less sets application cursor keys");
    e.feed(&bytes[leave..]);
    assert!(!e.modes().alt_screen);
}

#[test]
fn iex_prompt_redraw_and_colours() {
    let bytes = capture("iex.bin");
    let mut e = emu(24, 80);
    e.feed(&bytes);
    let f = frame(&mut e);
    let s = screen(&f);
    // The 81-column banner wrapped onto a second row.
    assert!(f.rows[0].wrapped);
    assert!(s[3].starts_with("Interactive Elixir (1.20.5)"), "{s:#?}");
    // IEx redraws the edited line (ESC [A ESC [J) and prints the result in red.
    let red = s.iter().position(|l| l == "red").expect("output line");
    assert_eq!(f.rows[red].runs[0].style.fg, Color::Indexed(1));
    assert_eq!(
        s.iter()
            .filter(|l| l.starts_with("iex(1)> IO.puts"))
            .count(),
        1,
        "the redraw replaced the echoed line: {s:#?}"
    );
    assert!(s.iter().any(|l| l.starts_with("iex(2)>")));
    // The cursor waits after the prompt.
    let c = f.cursor.unwrap();
    assert_eq!(c.col, 8);
    assert!(find(&bytes, b"\x1b[31m").is_some());
}

#[test]
fn sgr_256_and_true_colour_and_attributes() {
    let mut e = emu(4, 40);
    e.feed(b"\x1b[1;3;4mA\x1b[0m\x1b[38;5;208mB\x1b[48;2;10;20;30mC\x1b[0m\x1b[7mD\x1b[0m\x1b[9;2mE\x1b[0m\x1b[4:3mF\x1b[0m");
    let f = frame(&mut e);
    let r = &f.rows[0];
    assert_eq!(r.text, "ABCDEF");
    let st = |i: usize| r.runs.iter().find(|x| x.col as usize == i).unwrap().style;
    assert_eq!(
        st(0).flags & (attr::BOLD | attr::ITALIC | attr::UNDERLINE),
        attr::BOLD | attr::ITALIC | attr::UNDERLINE
    );
    assert_eq!(st(1).fg, Color::Indexed(208));
    assert_eq!(st(2).bg, Color::Rgb(10, 20, 30));
    // Reverse video swaps the defaults.
    assert_eq!((st(3).fg, st(3).bg), (Color::Background, Color::Foreground));
    assert_eq!(
        st(4).flags & (attr::STRIKE | attr::DIM),
        attr::STRIKE | attr::DIM
    );
    assert_eq!(st(5).flags & attr::UNDERCURL, attr::UNDERCURL);
}

#[test]
fn wide_and_combining_characters_keep_the_grid() {
    let mut e = emu(2, 20);
    e.feed("a中b e\u{301}x".as_bytes());
    let f = frame(&mut e);
    let r = &f.rows[0];
    // The wide character takes two cells (a space for the second); the accent joins `e`.
    assert_eq!(r.text, "a中 b e\u{301}x");
    assert_eq!(r.byte_to_col(r.text.find('b').unwrap()), 3);
    assert_eq!(r.col_to_byte(3), r.text.find('b').unwrap());
    assert_eq!(r.byte_to_col(r.text.find('x').unwrap()), 6);
    assert_eq!(r.col_to_byte(6), r.text.find('x').unwrap());
    assert_eq!(r.byte_to_col(r.text.len()), 7);
}

#[test]
fn scroll_regions_insert_delete_and_erase() {
    let mut e = emu(5, 10);
    e.feed(b"1\r\n2\r\n3\r\n4\r\n5");
    // Region rows 2-4, scroll it up by one: 2 disappears, a blank row 4.
    e.feed(b"\x1b[2;4r\x1b[4;1H\n\x1b[r");
    assert_eq!(screen(&frame(&mut e)), ["1", "3", "4", "", "5"]);
    // Insert a line at row 2, delete characters, erase to end of line.
    e.feed(b"\x1b[2;1H\x1b[L\x1b[1;1Habcdef\x1b[1;2H\x1b[2P\x1b[1;4H\x1b[K");
    // (The inserted line pushed the last row off the screen.)
    assert_eq!(screen(&frame(&mut e)), ["ade", "", "3", "4", ""]);
    // Save and restore the cursor; erase the display.
    e.feed(b"\x1b[3;3H\x1b7\x1b[1;1H\x1b8X\x1b[2J");
    let f = frame(&mut e);
    assert!(screen(&f).iter().all(String::is_empty));
    assert_eq!(f.cursor.map(|c| (c.row, c.col)), Some((2, 3)));
}

#[test]
fn autowrap_tabs_and_title() {
    let mut e = emu(3, 10);
    e.feed(b"\x1b]0;my title\x07abcdefghijKL\r\n\tX");
    let f = frame(&mut e);
    assert_eq!(screen(&f), ["abcdefghij", "KL", "        X"]);
    assert!(f.rows[0].wrapped && !f.rows[1].wrapped);
    assert_eq!(e.take_title(), Some(Some("my title".to_owned())));
    assert_eq!(e.take_title(), None);
}

#[test]
fn device_queries_are_answered() {
    let mut e = emu(5, 20);
    let mut out = Vec::new();
    e.feed(b"ab\x1b[6n");
    e.take_replies(&mut out);
    assert_eq!(out, b"\x1b[1;3R");
    out.clear();
    e.feed(b"\x1b[c");
    e.take_replies(&mut out);
    assert!(
        out.starts_with(b"\x1b[?6"),
        "{:?}",
        String::from_utf8_lossy(&out)
    );
    out.clear();
    // Background colour query (vim asks at startup).
    e.feed(b"\x1b]11;?\x07");
    e.take_replies(&mut out);
    assert!(
        out.starts_with(b"\x1b]11;rgb:"),
        "{:?}",
        String::from_utf8_lossy(&out)
    );
}

#[test]
fn cursor_shapes_and_hiding() {
    let mut e = emu(2, 10);
    e.feed(b"\x1b[6 q");
    assert_eq!(frame(&mut e).cursor.unwrap().shape, CursorShape::Beam);
    e.feed(b"\x1b[4 q");
    assert_eq!(frame(&mut e).cursor.unwrap().shape, CursorShape::Underline);
    e.feed(b"\x1b[?25l");
    assert_eq!(frame(&mut e).cursor, None);
}

#[test]
fn bracketed_paste_and_mouse_modes() {
    let mut e = emu(2, 10);
    e.feed(b"\x1b[?2004h\x1b[?1002h\x1b[?1006h\x1b[?1007h");
    let m = e.modes();
    assert!(m.bracketed_paste && m.mouse_drag && m.mouse_sgr && m.alternate_scroll);
    e.feed(b"\x1b[?2004l\x1b[?1002l");
    assert!(!e.modes().bracketed_paste && !e.modes().mouse());
}

#[test]
fn synchronized_updates_are_held_until_the_end() {
    let mut e = emu(2, 10);
    e.feed(b"\x1b[?2026hhidden");
    assert!(e.sync_deadline().is_some());
    assert_eq!(screen(&frame(&mut e))[0], "", "held during the update");
    e.feed(b"\x1b[?2026l");
    assert_eq!(screen(&frame(&mut e))[0], "hidden");
    // A program that never ends the update: the UI flushes it at the deadline.
    e.feed(b"\x1b[?2026h!");
    e.flush_sync();
    assert_eq!(screen(&frame(&mut e))[0], "hidden!");
}

#[test]
fn damage_rebuilds_only_changed_rows_and_hashes_follow_content() {
    let mut e = emu(4, 20);
    e.feed(b"one\r\ntwo\r\nthree\r\n");
    let mut f = Frame::default();
    assert!(e.snapshot(&mut f));
    let hashes: Vec<u64> = f.rows.iter().map(|r| r.hash).collect();
    // Nothing new: nothing changed.
    assert!(!e.snapshot(&mut f));
    e.feed(b"four");
    assert!(e.snapshot(&mut f));
    assert_eq!(
        &hashes[..3],
        &f.rows[..3].iter().map(|r| r.hash).collect::<Vec<_>>()[..]
    );
    // Scrolling moves rows: the same text keeps its hash in its new row.
    e.feed(b"\r\nfive");
    e.snapshot(&mut f);
    assert_eq!(f.rows[0].text, "two");
    assert_eq!(f.rows[0].hash, hashes[1]);
}

#[test]
fn scrollback_is_bounded_and_truncation_is_counted() {
    let mut e = Emu::new(Size::new(3, 10), 50);
    for _ in 0..80 {
        e.feed(b"line\r\n");
    }
    let mut f = Frame::default();
    e.snapshot(&mut f);
    assert_eq!(f.history, 50);
    assert!(f.truncated());
    assert!(f.dropped >= 25 && f.dropped <= 30, "{}", f.dropped);
    e.scroll(1000);
    e.snapshot(&mut f);
    assert_eq!(f.display_offset, 50, "clamped to the history");
    e.scroll_to_bottom();
    e.snapshot(&mut f);
    assert_eq!(f.display_offset, 0);
}

#[test]
fn scrolled_view_stays_put_while_output_arrives() {
    let mut e = emu(3, 10);
    for i in 0..20u8 {
        e.feed(&[b'a' + i, b'\r', b'\n']);
    }
    e.scroll(5);
    let before = screen(&frame(&mut e));
    e.feed(b"new\r\nlines\r\n");
    assert_eq!(
        screen(&frame(&mut e)),
        before,
        "the history view does not move"
    );
}

#[test]
fn selection_copies_text_across_rows_and_words() {
    let mut e = emu(3, 20);
    e.feed(b"hello world\r\nsecond line");
    e.select_start(0, 6, false, SelectKind::Simple);
    e.select_update(1, 5, true);
    assert_eq!(e.selection_text().unwrap(), "world\nsecond");
    let f = frame(&mut e);
    let s = f.selection.unwrap();
    assert_eq!((s.start, s.end), ((0, 6), (1, 5)));
    e.select_start(1, 8, false, SelectKind::Word);
    assert_eq!(e.selection_text().unwrap(), "line");
    e.select_start(0, 2, false, SelectKind::Line);
    assert_eq!(e.selection_text().unwrap(), "hello world\n");
    e.select_clear();
    assert_eq!(e.selection_text(), None);
    e.select_all();
    assert!(e.selection_text().unwrap().contains("second line"));
    // The whole text, without changing the selection (O-01).
    e.select_clear();
    let all = e.all_text();
    assert!(all.starts_with("hello world\nsecond line"), "{all:?}");
    assert_eq!(e.selection_text(), None);
}

#[test]
fn resize_reflows_the_primary_screen() {
    let mut e = emu(4, 10);
    e.feed(b"0123456789abcde");
    assert_eq!(screen(&frame(&mut e))[..2], ["0123456789", "abcde"]);
    e.resize(Size::new(4, 20));
    assert_eq!(screen(&frame(&mut e))[0], "0123456789abcde");
    // Narrower: the rows above the cursor's go into the history.
    e.resize(Size::new(4, 5));
    let s = screen(&frame(&mut e));
    assert_eq!(s[0], "abcde");
    e.scroll(2);
    let s = screen(&frame(&mut e));
    assert_eq!(s[..3], ["01234", "56789", "abcde"]);
}

#[test]
fn osc52_copies_but_never_reads_the_clipboard() {
    let mut e = emu(2, 10);
    // "aGk=" is base64 for "hi".
    e.feed(b"\x1b]52;c;aGk=\x07");
    assert_eq!(e.take_clipboard().as_deref(), Some("hi"));
    let mut out = Vec::new();
    e.feed(b"\x1b]52;c;?\x07");
    e.take_replies(&mut out);
    assert!(out.is_empty(), "clipboard reads are refused");
}

#[test]
fn cursor_line_is_the_live_row_at_the_cursor() {
    let mut e = emu(4, 40);
    e.feed(b"Compiling 1 file (.ex)\r\n\x1b[36m:ok\x1b[0m\r\niex(3)> ");
    assert_eq!(e.cursor_line(), ("iex(3)>".to_owned(), 8));
    e.feed(b"Enum.ma");
    assert_eq!(e.cursor_line(), ("iex(3)> Enum.ma".to_owned(), 15));
    // Scrolled back: still the live row.
    e.feed(b"\r\n\r\n\r\n\r\n\r\niex(4)> ");
    e.scroll(3);
    assert_eq!(e.cursor_line().0, "iex(4)>");
}

/// ZED-35: an accent joins its letter's cell; an emoji ZWJ sequence takes the cells its
/// parts take (2 + 2, as wcwidth counts it, so the cursor agrees with shells and line
/// editors) and is drawn as its parts; a CJK character takes 2. Nothing is lost or shifted.
#[test]
fn graphemes_keep_their_text_and_the_cursor_agrees() {
    let mut e = emu(2, 20);
    e.feed("e\u{301} \u{1F469}\u{200D}\u{1F4BB} \u{6F22}|".as_bytes());
    let f = frame(&mut e);
    let r = &f.rows[0];
    let col = |c: char| r.byte_to_col(r.text.find(c).unwrap());
    assert_eq!(col('\u{301}'), 0);
    assert_eq!(col('\u{1F469}'), 2);
    assert_eq!(col('\u{200D}'), 2, "the joiner stays with the first emoji");
    assert_eq!(col('\u{1F4BB}'), 4);
    assert_eq!(col('\u{6F22}'), 7);
    assert_eq!(col('|'), 9);
    assert_eq!(f.cursor.map(|c| (c.row, c.col)), Some((0, 10)));
    let kept: String = r.text.chars().filter(|c| *c != ' ').collect();
    assert_eq!(kept, "e\u{301}\u{1F469}\u{200D}\u{1F4BB}\u{6F22}|");
}
