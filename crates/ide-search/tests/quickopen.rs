//! Quick-open ranking expectations and properties (ticket B-04).

#![allow(clippy::disallowed_macros)] // HOT-OK: tests only

mod common;

use ide_search::{CandidateKind, Candidates, QuickOpen};
use proptest::prelude::*;

fn set(kind: CandidateKind, items: &[&str]) -> Candidates {
    let mut c = Candidates::new();
    for s in items {
        c.push(kind, s);
    }
    c
}

fn top(c: &Candidates, q: &str) -> Vec<String> {
    QuickOpen::new(10)
        .update(c, q)
        .iter()
        .map(|m| c.get(m.index).to_owned())
        .collect()
}

#[test]
fn exact_filename_first() {
    let c = set(
        CandidateKind::Path,
        &[
            "lib/sample_bank/accounts/account_manager.ex",
            "lib/accounts/manager.ex",
            "test/sample_bank/account_test.exs",
            "lib/sample_bank/very/deep/directory/account.ex",
            "lib/sample_bank/accountant.ex",
        ],
    );
    assert_eq!(
        top(&c, "account")[0],
        "lib/sample_bank/very/deep/directory/account.ex"
    );
    assert_eq!(
        top(&c, "account.ex")[0],
        "lib/sample_bank/very/deep/directory/account.ex"
    );
    assert_eq!(top(&c, "acctest")[0], "test/sample_bank/account_test.exs");
}

#[test]
fn path_segments_and_basename() {
    let c = set(
        CandidateKind::Path,
        &[
            "lib/my_app_web/live/user_live/index.ex",
            "lib/my_app_web/controllers/user_controller.ex",
            "lib/my_app/users/user.ex",
            "lib/uncontrolled_userland.ex",
        ],
    );
    // Segment starts (`u`ser_`c`ontroller) beat letters scattered inside words.
    assert_eq!(
        top(&c, "uc")[0],
        "lib/my_app_web/controllers/user_controller.ex"
    );
    // `/` in the query matches separators; `\` is treated as `/`.
    assert_eq!(
        top(&c, "live/index")[0],
        "lib/my_app_web/live/user_live/index.ex"
    );
    assert_eq!(
        top(&c, "live\\index")[0],
        "lib/my_app_web/live/user_live/index.ex"
    );
    // The basename wins over the same letters in a directory.
    assert_eq!(top(&c, "user")[0], "lib/my_app/users/user.ex");
}

#[test]
fn symbols_rank_like_the_demo() {
    let c = set(
        CandidateKind::Symbol,
        &[
            "SampleBank.Ledger.post/3",
            "SampleBank.Audit.log/1",
            "SampleBank.Account",
            "SampleBank.Account.deposit/2",
            "SampleBank.Account.balance/1",
            "AccountTest \"deposit adds money\"",
        ],
    );
    assert_eq!(top(&c, "sbad")[0], "SampleBank.Account.deposit/2");
    assert_eq!(top(&c, "deposit")[0], "SampleBank.Account.deposit/2");
    assert_eq!(top(&c, "SampleBank.Account")[0], "SampleBank.Account");
    assert_eq!(
        top(&c, "deposit adds")[0],
        "AccountTest \"deposit adds money\""
    );
    assert_eq!(top(&c, "balance/1")[0], "SampleBank.Account.balance/1");
}

#[test]
fn bias_breaks_ties_and_empty_query_keeps_order() {
    let mut c = set(CandidateKind::Path, &["lib/b.ex", "lib/a.ex", "lib/c.ex"]);
    assert_eq!(top(&c, ""), ["lib/b.ex", "lib/a.ex", "lib/c.ex"]);
    c.set_bias(2, 1);
    assert_eq!(top(&c, "")[0], "lib/c.ex");
    assert_eq!(top(&c, "lib")[0], "lib/c.ex");
}

#[test]
fn ranking_is_stable_across_keystrokes() {
    // Candidates with equal scores keep the same relative order as the query grows.
    let paths = common::synth::paths(5_000, 7);
    let c = Candidates::from_paths(paths.iter().map(String::as_str));
    let mut qo = QuickOpen::new(50);
    let a: Vec<u32> = qo.update(&c, "acc").iter().map(|m| m.index).collect();
    let _ = qo.update(&c, "acco");
    let b: Vec<u32> = qo.update(&c, "acc").iter().map(|m| m.index).collect();
    assert_eq!(a, b);
}

/// The reference: ASCII-case-insensitive subsequence, `\` as `/`, spaces ignored.
fn naive_matches(q: &str, c: &str) -> bool {
    let norm = |b: u8| {
        if b == b'\\' {
            b'/'
        } else {
            b.to_ascii_lowercase()
        }
    };
    let q: Vec<u8> = q.bytes().filter(|&b| b != b' ').map(norm).collect();
    let mut qi = 0;
    for b in c.bytes().map(norm) {
        if qi < q.len() && b == q[qi] {
            qi += 1;
        }
    }
    qi == q.len()
}

fn candidate() -> impl Strategy<Value = String> {
    proptest::string::string_regex("[a-cA-C_/.]{0,12}").unwrap()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    #[test]
    fn every_result_matches_and_none_is_missed(
        cands in proptest::collection::vec(candidate(), 0..60),
        query in "[a-cA-C/._ ]{0,4}",
    ) {
        let mut c = Candidates::new();
        for s in &cands {
            c.push(CandidateKind::Path, s);
        }
        let mut qo = QuickOpen::new(1_000);
        let res = qo.update(&c, &query).to_vec();
        let expected = cands.iter().filter(|s| naive_matches(&query, s)).count();
        prop_assert_eq!(qo.total_matches(), expected);
        prop_assert_eq!(res.len(), expected);
        let mut pos = Vec::new();
        for m in &res {
            let s = &cands[m.index as usize];
            prop_assert!(naive_matches(&query, s), "{:?} !~ {:?}", query, s);
            // Positions are an increasing alignment of the query.
            qo.positions(&c, m.index, &mut pos);
            let q: Vec<u8> = query.bytes().filter(|&b| b != b' ').collect();
            prop_assert_eq!(pos.len(), q.len());
            prop_assert!(pos.windows(2).all(|w| w[0] < w[1]));
        }
        // Sorted by score desc, then length asc, then index asc (the empty query keeps
        // the set's order).
        let empty = query.trim().is_empty();
        for w in res.windows(2) {
            if empty {
                prop_assert!(w[0].index < w[1].index);
                continue;
            }
            prop_assert!((w[0].score, std::cmp::Reverse(w[0].len), std::cmp::Reverse(w[0].index))
                > (w[1].score, std::cmp::Reverse(w[1].len), std::cmp::Reverse(w[1].index)));
        }
    }

    #[test]
    fn narrowing_equals_scoring_from_scratch(
        cands in proptest::collection::vec(candidate(), 0..60),
        typed in proptest::collection::vec("[a-c/._]{0,4}", 1..8),
        limit in 1usize..20,
    ) {
        let mut c = Candidates::new();
        for s in &cands {
            c.push(CandidateKind::Path, s);
        }
        let mut inc = QuickOpen::new(limit);
        for q in &typed {
            let a = inc.update(&c, q).to_vec();
            let b = QuickOpen::new(limit).update(&c, q).to_vec();
            prop_assert_eq!(a, b);
        }
    }
}
