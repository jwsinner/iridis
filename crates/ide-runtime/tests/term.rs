//! ETF decoding of bounded terms: the golden payload written by the Erlang helper
//! (`helper/bench/iridis_helper_bench.erl` `golden/0`, OTP 27, every marker kind), hostile
//! input, and the request writer.

#![allow(missing_docs)]

use ide_runtime::helper::term::EtfWriter;
use ide_runtime::helper::{CutReason, DecodeError, Term, TermKind, TermTree};
use proptest::prelude::*;

const GOLDEN: &[u8] = include_bytes!("data/golden.etf");

#[test]
fn golden_payload_decodes_markers_as_node_kinds() {
    let t = TermTree::decode(GOLDEN).unwrap();
    let r = t.root();
    let get = |k: &str| t.map_get(r, k).unwrap_or_else(|| panic!("{k}"));
    assert!(t.is_truncated(r));

    match t.get(get("list")) {
        Term::List {
            elems,
            omitted,
            improper,
        } => {
            assert_eq!((elems.len(), omitted, improper), (100, 50, false));
            assert_eq!(t.as_int(elems[99]), Some(100));
        }
        o => panic!("{o:?}"),
    }
    assert!(
        matches!(t.get(get("bin")), Term::Binary { bytes, total: 5000 } if bytes.len() == 4096)
    );
    assert!(matches!(
        t.get(get("password")),
        Term::Masked {
            kind: TermKind::Binary
        }
    ));
    assert!(
        matches!(t.get(get("url")), Term::MaskedUrl { bytes } if bytes == b"ecto://u:*****@h/db")
    );
    let opts = t.list(get("opts"));
    assert_eq!(t.as_atom(t.tuple(opts[0])[0]), Some("api_key"));
    assert!(matches!(
        t.get(t.tuple(opts[0])[1]),
        Term::Masked {
            kind: TermKind::List
        }
    ));
    assert_eq!(t.as_int(t.tuple(opts[1])[1]), Some(80));
    // A user tuple starting with '$iridis' comes back as itself.
    let tag = t.tuple(get("tag"));
    assert_eq!(
        (t.as_atom(tag[0]), t.as_atom(tag[1])),
        (Some("$iridis"), Some("fake"))
    );
    match t.get(get("fun")) {
        Term::Fun {
            module,
            name,
            arity,
        } => assert_eq!((t.atom(module), t.atom(name), arity), ("lists", "map", 2)),
        o => panic!("{o:?}"),
    }
    match t.get(get("improper")) {
        Term::List {
            elems,
            improper: true,
            ..
        } => assert_eq!(elems.len(), 3),
        o => panic!("{o:?}"),
    }
    assert_eq!(t.list(get("improper")).len(), 2);
    assert!(matches!(t.get(get("big")), Term::BigIntOmitted { .. }));
    assert_eq!(t.as_int(get("int")), Some(-5));
    assert_eq!(t.get(get("float")), Term::Float(1.5));
    assert!(
        matches!(t.get(get("bignum")), Term::BigInt { negative: false, magnitude } if magnitude.len() == 9)
    );
    assert!(matches!(
        t.get(get("bits")),
        Term::Bitstring {
            last_bits: 3,
            total_bits: 3,
            ..
        }
    ));
    assert!(matches!(t.get(get("map")), Term::Map { pairs, omitted: 20 } if pairs.len() == 200));
    assert!(
        matches!(t.get(get("tuple")), Term::Tuple { elems, omitted: 30 } if elems.len() == 100)
    );
    assert_eq!(t.as_binary(get("utf8")), Some("héllo".as_bytes()));
    assert_eq!(t.as_atom(get("atom")), Some("Elixir.Foo.Bar"));
    let pid = t.as_pid(get("pid")).unwrap();
    assert_eq!(
        (t.atom(pid.node), pid.id, pid.serial),
        ("nonode@nohost", 10, 0)
    );
    // Depth limit 8: the root map plus seven tuples {a, ..} .. {g, ..} survive; {h, {i}} is cut.
    let mut n = get("deep");
    let mut kept = 0;
    while let [_, inner] = t.tuple(n) {
        n = *inner;
        kept += 1;
    }
    assert!(matches!(
        t.get(n),
        Term::Cut {
            reason: CutReason::Depth,
            kind: TermKind::Tuple,
            size: 2
        }
    ));
    assert_eq!(kept, 7);
    assert_eq!(t.masked_count(r), 3);
}

#[test]
fn every_truncation_of_a_payload_fails_cleanly() {
    for end in 0..GOLDEN.len() {
        assert!(TermTree::decode(&GOLDEN[..end]).is_err(), "prefix {end}");
    }
    let mut trailing = GOLDEN.to_vec();
    trailing.push(0);
    assert_eq!(
        TermTree::decode(&trailing).unwrap_err(),
        DecodeError::Trailing
    );
}

#[test]
fn hostile_lengths_and_nesting_are_rejected() {
    // A list claiming 4 billion elements, a map claiming 2^31 pairs, a huge binary.
    for bad in [
        &[131, 108, 0xff, 0xff, 0xff, 0xff][..],
        &[131, 116, 0x7f, 0xff, 0xff, 0xff],
        &[131, 109, 0xff, 0xff, 0xff, 0xff, 1],
        &[131, 80, 0, 0, 0, 1],
        &[130, 106],
    ] {
        assert!(TermTree::decode(bad).is_err());
    }
    // 10,000 nested single-element lists: too deep, not a stack overflow.
    let mut deep = vec![131];
    for _ in 0..10_000 {
        deep.extend_from_slice(&[108, 0, 0, 0, 1]);
    }
    deep.extend(std::iter::repeat_n(106, 10_001));
    assert_eq!(TermTree::decode(&deep).unwrap_err(), DecodeError::TooDeep);
}

proptest! {
    #[test]
    fn garbage_never_panics(bytes in proptest::collection::vec(any::<u8>(), 0..512)) {
        let mut input = vec![131];
        input.extend_from_slice(&bytes);
        let _ = TermTree::decode(&input);
    }

    #[test]
    fn mutated_golden_never_panics(i in 0..GOLDEN.len(), b in any::<u8>()) {
        let mut input = GOLDEN.to_vec();
        input[i] = b;
        if let Ok(t) = TermTree::decode(&input) {
            let _ = t.is_truncated(t.root());
        }
    }
}

#[test]
fn writer_round_trips_through_the_decoder() {
    let mut w = EtfWriter::new();
    w.map(6)
        .atom("target")
        .tuple(2)
        .atom("name")
        .binary(b"Elixir.Foo")
        .atom("limit")
        .int(500)
        .atom("neg")
        .int(-70_000)
        .atom("huge")
        .int(i64::MIN)
        .atom("flag")
        .bool(true)
        .atom("pids")
        .list(1)
        .pid("a@b", 1, 2, 3)
        .nil();
    let t = TermTree::decode(&w.finish()).unwrap();
    let r = t.root();
    assert_eq!(t.as_int(t.map_get(r, "limit").unwrap()), Some(500));
    assert_eq!(t.as_int(t.map_get(r, "neg").unwrap()), Some(-70_000));
    assert_eq!(t.as_int(t.map_get(r, "huge").unwrap()), Some(i64::MIN));
    assert_eq!(t.as_atom(t.map_get(r, "flag").unwrap()), Some("true"));
    let target = t.tuple(t.map_get(r, "target").unwrap());
    assert_eq!(t.as_binary(target[1]), Some(&b"Elixir.Foo"[..]));
    let pid = t.as_pid(t.list(t.map_get(r, "pids").unwrap())[0]).unwrap();
    assert_eq!(
        (t.atom(pid.node), pid.id, pid.serial, pid.creation),
        ("a@b", 1, 2, 3)
    );
}
