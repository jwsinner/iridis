//! Property tests for `Reformat` (C-07, ADR 0361): the plan always produces the formatted
//! text (with a selection of everything too); mapped
//! offsets are in bounds, on char boundaries and in order.

#![allow(clippy::disallowed_macros)] // HOT-OK: tests only

use ide_doc::Reformat;
use proptest::prelude::*;

fn line() -> impl Strategy<Value = String> {
    prop::collection::vec(
        prop_oneof![
            Just("def"),
            Just(" "),
            Just("  "),
            Just("x"),
            Just("("),
            Just(")"),
            Just(","),
            Just("é"),
            Just("😀"),
            Just("\r"),
        ],
        0..6,
    )
    .prop_map(|v| v.concat())
}

fn text() -> impl Strategy<Value = Vec<String>> {
    prop::collection::vec(line(), 0..12)
}

fn join(lines: &[String], trailing: bool) -> String {
    let mut s = lines.join("\n");
    if trailing {
        s.push('\n');
    }
    s
}

/// A "formatted" version: some lines re-indented or squeezed, some dropped or added.
fn reformat(lines: &[String], seed: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        match seed.get(i).copied().unwrap_or(0) % 5 {
            0 => out.push(l.clone()),
            1 => out.push(format!("  {}", l.trim())),
            2 => out.push(l.split_whitespace().collect::<Vec<_>>().join(" ")),
            3 => {}
            _ => {
                out.push(l.clone());
                out.push(String::new());
            }
        }
    }
    out
}

fn boundaries(s: &str) -> Vec<usize> {
    s.char_indices().map(|(i, _)| i).chain([s.len()]).collect()
}

/// `old` with the plan's pieces applied last first.
fn by_pieces(r: &Reformat, old: &str) -> String {
    let mut s = old.to_owned();
    let pieces: Vec<_> = r.pieces(old).collect();
    for w in pieces.windows(2) {
        assert!(w[0].0.end <= w[1].0.start, "pieces in order and disjoint");
    }
    for (old_range, text) in pieces.into_iter().rev() {
        s.replace_range(old_range, text);
    }
    s
}

proptest! {
    #[test]
    fn plan_reaches_the_formatted_text(
        lines in text(), seed in prop::collection::vec(any::<u8>(), 12), t1: bool, t2: bool
    ) {
        let old = join(&lines, t1);
        let new = join(&reformat(&lines, &seed), t2);
        match Reformat::plan(&old, &new, None) {
            None => prop_assert_eq!(&old, &new),
            Some(r) => {
                prop_assert_eq!(r.apply(&old), new.clone());
                prop_assert_eq!(by_pieces(&r, &old), new.clone());
                let mut last = 0;
                for b in boundaries(&old) {
                    let m = r.map(&old, b);
                    prop_assert!(m <= new.len());
                    prop_assert!(new.is_char_boundary(m), "{} -> {}", b, m);
                    prop_assert!(m >= last, "not monotonic: {} -> {} < {}", b, m, last);
                    last = m;
                }
            }
        }
    }

    #[test]
    fn selection_plans_stay_valid(
        lines in text(), seed in prop::collection::vec(any::<u8>(), 12), a in 0.0..1.0f64, len in 0.0..0.5f64
    ) {
        let old = join(&lines, true);
        let new = join(&reformat(&lines, &seed), true);
        let b = boundaries(&old);
        let s = b[((b.len() - 1) as f64 * a) as usize];
        let e = b[(((b.len() - 1) as f64 * (a + len)).min((b.len() - 1) as f64)) as usize].max(s);
        if let Some(r) = Reformat::plan(&old, &new, Some(s..e)) {
            let out = r.apply(&old);
            prop_assert_eq!(by_pieces(&r, &old), out.clone());
            // Hunks apply whole: the edit may start on an earlier line only when a hunk
            // spanning both lines touches the selection; it never reaches past the text.
            prop_assert!(r.range().end <= old.len());
            for bb in boundaries(&old) {
                let m = r.map(&old, bb);
                prop_assert!(m <= out.len() && out.is_char_boundary(m));
            }
        }
        // Selecting everything formats everything.
        let all = Reformat::plan(&old, &new, Some(0..old.len()));
        prop_assert_eq!(all.map_or(old.clone(), |r| r.apply(&old)), new);
    }
}
