//! Property tests: edits against a naive `String` model, consumers replaying the change
//! log, undo/redo, view sync, position conversion with non-ASCII text, decode round trip.

#![allow(clippy::disallowed_macros)] // HOT-OK: tests only

mod common;

use ide_doc::{Cursor, DocStore, Document, LoadedFile, Pos, Rope, ViewEdit};
use proptest::prelude::*;

/// Text pieces mixing ASCII, multi-byte chars, emoji (UTF-16 surrogate pairs), CRLF, CR.
fn piece() -> impl Strategy<Value = String> + Clone {
    prop::collection::vec(
        prop_oneof![
            Just("a"),
            Just("xyz"),
            Just(" "),
            Just("\n"),
            Just("\r\n"),
            Just("\r"),
            Just("é"),
            Just("中文"),
            Just("😀"),
            Just("\u{FEFF}"),
            Just("def f(x), do: x\n"),
        ],
        0..6,
    )
    .prop_map(|v| v.concat())
}

#[derive(Clone, Debug)]
enum Op {
    /// Replace chars `[a, a+len)` (as fractions of the char count) with text.
    Replace(f64, f64, String),
    /// Several replaces in one transaction; `rollback` drops it instead of committing.
    Tx(Vec<(f64, f64, String)>, bool),
    Undo,
    Redo,
    Break,
    Poll,
}

fn op() -> impl Strategy<Value = Op> {
    let rep = (0.0..=1.0f64, 0.0..=0.3f64, piece());
    prop_oneof![
        6 => rep.clone().prop_map(|(a, l, t)| Op::Replace(a, l, t)),
        2 => (prop::collection::vec(rep, 1..4), any::<bool>()).prop_map(|(v, r)| Op::Tx(v, r)),
        2 => Just(Op::Undo),
        1 => Just(Op::Redo),
        1 => Just(Op::Break),
        2 => Just(Op::Poll),
    ]
}

/// Char-boundary byte range of `text` from fractions.
fn range(text: &str, a: f64, len: f64) -> std::ops::Range<usize> {
    let bounds: Vec<usize> = text
        .char_indices()
        .map(|(i, _)| i)
        .chain([text.len()])
        .collect();
    let n = bounds.len() - 1;
    let s = ((a * n as f64) as usize).min(n);
    let e = (s + (len * n as f64) as usize).min(n);
    bounds[s]..bounds[e]
}

proptest! {
    // 256 cases by default; `PROPTEST_CASES=n` for more.
    #![proptest_config(ProptestConfig::default())]

    #[test]
    fn edits_match_string_model(init in piece(), ops in prop::collection::vec(op(), 0..40)) {
        let mut store = DocStore::new();
        let id = store.create(&init);
        let d = store.get_mut(id).unwrap();
        let mut model = init.clone();
        let mut cur = Cursor::new(d);
        let mut mirror = init.clone();
        // Text after each committed non-undo change, to check undo against.
        let mut states = vec![init.clone()];
        for op in ops {
            match op {
                Op::Replace(a, l, t) => {
                    let r = range(&model, a, l);
                    let changed = d.replace(r.clone(), &t).unwrap().changed();
                    model.replace_range(r, &t);
                    if changed { states.push(model.clone()); }
                }
                Op::Tx(reps, rollback) => {
                    let mut tx = d.transaction().unwrap();
                    let mut m = model.clone();
                    for (a, l, t) in reps {
                        let r = range(&m, a, l);
                        tx.replace(r.clone(), &t).unwrap();
                        m.replace_range(r, &t);
                    }
                    prop_assert_eq!(tx.rope().to_string(), m.clone());
                    if rollback {
                        drop(tx);
                    } else if tx.commit().changed() {
                        model = m;
                        states.push(model.clone());
                    }
                }
                Op::Undo => {
                    if d.undo().unwrap().is_some() {
                        model = d.text_string();
                        // Undo always lands on a state seen before.
                        prop_assert!(states.contains(&model));
                    }
                }
                Op::Redo => { if d.redo().unwrap().is_some() { model = d.text_string(); } }
                Op::Break => d.break_undo_group(),
                Op::Poll => common::replay(&mut mirror, cur.poll(d), d),
            }
            prop_assert_eq!(d.text_string(), model.clone());
            prop_assert_eq!(d.len(), model.len());
        }
        common::replay(&mut mirror, cur.poll(d), d);
        prop_assert_eq!(&mirror, &model);
        // Redo to the top, then undo everything: back to the initial text; redo
        // everything: back to the top.
        while d.redo().unwrap().is_some() {}
        let end = d.text_string();
        while d.undo().unwrap().is_some() {}
        prop_assert_eq!(d.text_string(), init.clone());
        while d.redo().unwrap().is_some() {}
        prop_assert_eq!(d.text_string(), end);
        common::replay(&mut mirror, cur.poll(d), d);
        prop_assert_eq!(mirror, d.text_string());
    }

    #[test]
    fn positions_match_naive(text in piece().prop_flat_map(|a| piece().prop_map(move |b| format!("{a}{b}{a}")))) {
        let d = Document::from_text(DocStore::new().create(""), &text);
        let lines: Vec<usize> = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(i, _)| i + 1))
            .collect();
        prop_assert_eq!(d.line_count(), lines.len());
        for (b, _) in text.char_indices().chain([(text.len(), ' ')]) {
            let line = lines.partition_point(|&s| s <= b) - 1;
            let start = lines[line];
            let p = d.pos(b);
            prop_assert_eq!(p, Pos { line: line as u32, col: (b - start) as u32 });
            prop_assert_eq!(d.byte_of(p), Some(b));
            let u16col = text[start..b].encode_utf16().count() as u32;
            let pu = d.pos_utf16(b);
            prop_assert_eq!(pu, Pos { line: line as u32, col: u16col });
            prop_assert_eq!(d.byte_of_utf16(pu), Some(b));
            let ccol = text[start..b].chars().count() as u32;
            prop_assert_eq!(d.pos_chars(b), Pos { line: line as u32, col: ccol });
        }
        // Past the end of a line's content: refused.
        for (line, &s) in lines.iter().enumerate() {
            let end = lines.get(line + 1).map_or(text.len(), |n| n - 1);
            prop_assert_eq!(d.byte_of(Pos { line: line as u32, col: (end - s + 1) as u32 }), None);
        }
    }

    #[test]
    fn positions_match_naive_across_chunks(
        parts in prop::collection::vec((piece(), 0usize..400), 1..12),
        samples in prop::collection::vec(0.0..=1.0f64, 1..40),
    ) {
        // Long lines (several chunks, columns past the short-scan limit) and many lines.
        let text: String = parts.iter().map(|(p, n)| {
            let mut s = p.repeat(1 + n / 8);
            s.push_str(&"x".repeat(*n * 3));
            s
        }).collect();
        let d = Document::from_text(DocStore::new().create(""), &text);
        let lines: Vec<usize> = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(i, _)| i + 1))
            .collect();
        let bounds: Vec<usize> = text.char_indices().map(|(i, _)| i).chain([text.len()]).collect();
        for f in samples {
            let b = bounds[((f * (bounds.len() - 1) as f64) as usize).min(bounds.len() - 1)];
            let line = lines.partition_point(|&s| s <= b) - 1;
            let start = lines[line];
            let p = d.pos(b);
            prop_assert_eq!(p, Pos { line: line as u32, col: (b - start) as u32 });
            prop_assert_eq!(d.byte_of(p), Some(b));
            let pu = d.pos_utf16(b);
            prop_assert_eq!(pu.col as usize, text[start..b].encode_utf16().count());
            prop_assert_eq!(d.byte_of_utf16(pu), Some(b));
            let pc = d.pos_chars(b);
            prop_assert_eq!(pc.col as usize, text[start..b].chars().count());
            prop_assert_eq!(d.byte_of_chars(pc), Some(b));
            // A byte inside a multi-byte char floors to its start.
            if b + 1 < text.len() && !text.is_char_boundary(b + 1) {
                prop_assert_eq!(d.pos(b + 1), p);
            }
        }
        for (line, &s) in lines.iter().enumerate() {
            let end = lines.get(line + 1).map_or(text.len(), |n| n - 1);
            let u = text[s..end].encode_utf16().count() as u32;
            prop_assert_eq!(d.byte_of_utf16(Pos { line: line as u32, col: u }), Some(end));
            prop_assert_eq!(d.byte_of_utf16(Pos { line: line as u32, col: u + 1 }), None);
            let c = text[s..end].chars().count() as u32;
            prop_assert_eq!(d.byte_of_chars(Pos { line: line as u32, col: c + 1 }), None);
        }
    }

    #[test]
    fn view_sync_follows_the_view(
        init in piece(),
        batches in prop::collection::vec(prop::collection::vec((0.0..=1.0f64, 0.0..=1.0f64, piece()), 1..4), 0..20),
    ) {
        let mut view = Rope::from_str(&init);
        let mut store = DocStore::new();
        let opened = store.open_viewed(LoadedFile::untitled(init.as_str()), &view).unwrap();
        let d = store.get_mut(opened.id).unwrap();
        let mut cur = Cursor::new(d);
        let mut mirror = init.clone();
        for batch in batches {
            let mut edits: Vec<(usize, usize, usize, Rope)> = Vec::new();
            for (a, l, t) in batch {
                let s = view.to_string();
                let r = range(&s, a, l);
                view.remove(r.clone());
                view.insert(r.start, &t);
                edits.push((r.start, r.end, r.start + t.len(), view.clone()));
            }
            d.sync_from_view(edits.iter().map(|(s, o, n, r)| ViewEdit {
                start: *s, old_end: *o, new_end: *n, after: r,
            })).unwrap();
            prop_assert_eq!(d.rope(), &view);
            common::replay(&mut mirror, cur.poll(d), d);
            prop_assert_eq!(&mirror, &view.to_string());
        }
    }

    #[test]
    fn whole_text_replacements_are_narrowed_correctly(
        a in prop::collection::vec(piece(), 20..60).prop_map(|v| v.concat()),
        cut in 0.0..=1.0f64, len in 0.0..=0.2f64, ins in piece(),
    ) {
        let mut view = Rope::from_str(&a);
        let mut store = DocStore::new();
        let opened = store.open_viewed(LoadedFile::untitled(a.as_str()), &view).unwrap();
        let d = store.get_mut(opened.id).unwrap();
        let mut cur = Cursor::new(d);
        let mut b = a.clone();
        let r = range(&b, cut, len);
        b.replace_range(r, &ins);
        let old_len = view.len();
        view = Rope::from_str(&b);
        d.sync_from_view([ViewEdit { start: 0, old_end: old_len, new_end: b.len(), after: &view }]).unwrap();
        let mut mirror = a.clone();
        common::replay(&mut mirror, cur.poll(d), d);
        prop_assert_eq!(mirror, b);
    }

    #[test]
    fn decode_round_trips_valid_utf8(bom in any::<bool>(), text in piece()) {
        let mut bytes = Vec::new();
        if bom { bytes.extend_from_slice(b"\xEF\xBB\xBF"); }
        bytes.extend_from_slice(text.as_bytes());
        let f = LoadedFile::decode(None, bytes.clone(), None);
        prop_assert!(!f.is_lossy());
        let mut back = f.encoding().bom().to_vec();
        back.extend_from_slice(f.text().as_bytes());
        prop_assert_eq!(back, bytes);
    }
}
