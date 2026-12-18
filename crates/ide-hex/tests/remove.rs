//! C-15 removal planner on the spec §11.1 package fixtures (`fixtures/packages`) plus
//! synthetic layouts: first, middle and last entries, a commented entry, a multi-line tuple,
//! options, an umbrella child, a non-literal `deps`. Every edit's preview is compared byte
//! for byte with the applied text, through ide-doc (the editor's undo-group path) and the
//! atomic disk write (ADR 0440).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use ide_doc::DocStore;
use ide_hex::planner::{
    AddRequest, DepsShape, ManualReason, NotLiteral, Placement, PlanOutcome, RemoveOutcome,
    analyze, plan_add, plan_remove,
};
use proptest::prelude::*;

fn fixture(name: &str) -> String {
    let p = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/packages")
        .join(name)
        .join("mix.exs");
    std::fs::read_to_string(p).unwrap().replace("\r\n", "\n")
}

/// Plans the removal, checks every invariant, returns the new text.
fn removed(text: &str, name: &str) -> String {
    let RemoveOutcome::Edit { plan: p, entry } = plan_remove(text, name).unwrap() else {
        panic!("expected an edit, got {:?}", plan_remove(text, name));
    };
    assert_eq!(
        p.placement,
        Placement::Removed {
            name: entry.name.clone().unwrap()
        }
    );
    assert_eq!(p.tuple, text[entry.span.bytes()]);
    // Preview is byte-identical to the applied edit.
    assert_eq!(p.preview.after, p.new_text[p.preview.after_range.clone()]);
    assert!(p.preview.inserted.is_empty());
    let ls = text
        .lines()
        .nth(p.preview.first_line as usize)
        .unwrap_or("");
    assert!(p.preview.before.starts_with(ls.trim_end_matches('\r')));
    assert!(p.preview.before.contains(p.tuple.as_str()));
    assert_eq!(p.apply_to(text).unwrap(), p.new_text);
    // The editor path: the edits as one ide-doc transaction, one undo group.
    let mut store = DocStore::new();
    let id = store.create(text);
    let doc = store.get_mut(id).unwrap();
    let mut tx = doc.transaction().unwrap();
    for e in p.edits.iter().rev() {
        tx.replace(e.range.clone(), &e.text).unwrap();
    }
    tx.commit();
    assert_eq!(doc.text_string(), p.new_text);
    doc.undo().unwrap();
    assert_eq!(doc.text_string(), text, "one undo group");
    // The disk path: the bytes written are the preview's text.
    static N: AtomicUsize = AtomicUsize::new(0);
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "hex-remove-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&d).unwrap();
    let f = d.join("mix.exs");
    std::fs::write(&f, text).unwrap();
    p.apply_to_disk(&f).unwrap();
    assert_eq!(std::fs::read_to_string(&f).unwrap(), p.new_text);
    let _ = std::fs::remove_dir_all(&d);
    // Every other element is kept, byte for byte, in order.
    let before = analyze(text);
    let after = analyze(&p.new_text);
    assert!(matches!(after.shape, DepsShape::Literal { .. }));
    assert!(!after.has_errors);
    let old: Vec<&str> = before
        .entries
        .iter()
        .filter(|e| e.span != entry.span)
        .map(|e| &text[e.span.bytes()])
        .collect();
    let kept: Vec<&str> = after
        .entries
        .iter()
        .map(|e| &p.new_text[e.span.bytes()])
        .collect();
    assert_eq!(old, kept);
    // Nothing outside the list changed.
    let (a, b) = (
        before_list(text, &before.shape),
        before_list(&p.new_text, &after.shape),
    );
    assert_eq!(text[..a.0], p.new_text[..b.0]);
    assert_eq!(text[a.1..], p.new_text[b.1..]);
    p.new_text
}

fn before_list(_: &str, shape: &DepsShape) -> (usize, usize) {
    match shape {
        DepsShape::Literal { list, .. } => (list.start_byte as usize, list.end_byte as usize),
        _ => panic!(),
    }
}

/// The text of `deps` in `text` (the list literal).
fn list_of(text: &str) -> &str {
    match analyze(text).shape {
        DepsShape::Literal { list, .. } => &text[list.bytes()],
        s => panic!("{s:?}"),
    }
}

#[test]
fn first_middle_and_last_entries() {
    let t = fixture("declared");
    let n = removed(&t, "jason");
    assert_eq!(
        list_of(&n),
        "[\n      {:plug, \">= 1.14.0 and < 2.0.0\", override: true},\n      {:local_lib, path: \"../simple\"},\n      {:forked, git: \"https://example.invalid/forked.git\", tag: \"v1.0.0\"}\n    ]"
    );
    let n = removed(&t, "plug");
    assert_eq!(
        list_of(&n),
        "[\n      {:jason, \"~> 1.2\", only: [:dev, :test]},\n      {:local_lib, path: \"../simple\"},\n      {:forked, git: \"https://example.invalid/forked.git\", tag: \"v1.0.0\"}\n    ]"
    );
    let n = removed(&t, "local_lib");
    assert!(!n.contains("local_lib"));
    // Last: the comma after the new last element goes too (no trailing-comma style).
    let n = removed(&t, "forked");
    assert_eq!(
        list_of(&n),
        "[\n      {:jason, \"~> 1.2\", only: [:dev, :test]},\n      {:plug, \">= 1.14.0 and < 2.0.0\", override: true},\n      {:local_lib, path: \"../simple\"}\n    ]"
    );
    // The comment above `deps/0` is outside the list and untouched.
    assert!(n.contains("# Adding :jason again must route"));

    let t = fixture("simple");
    assert_eq!(
        list_of(&removed(&t, "jason")),
        "[\n      {:plug, \"~> 1.16\"}\n    ]"
    );
    assert_eq!(
        list_of(&removed(&t, "plug")),
        "[\n      {:jason, \"~> 1.4\"}\n    ]"
    );
}

#[test]
fn comments_stay_and_commented_entries_are_not_declarations() {
    let t = fixture("comments");
    // `# JSON` above jason stays: whole-line comments are never deleted.
    assert_eq!(
        list_of(&removed(&t, "jason")),
        "[\n      # JSON\n      # {:poison, \"~> 6.0\"},  <- commented out, must not count as declared\n      {:plug, \"~> 1.16\"}\n      # trailing comment after the last entry\n    ]"
    );
    assert_eq!(
        list_of(&removed(&t, "plug")),
        "[\n      # JSON\n      {:jason, \"~> 1.4\"}\n      # {:poison, \"~> 6.0\"},  <- commented out, must not count as declared\n      # trailing comment after the last entry\n    ]"
    );
    // The commented-out dependency is not declared: nothing to remove.
    assert_eq!(
        plan_remove(&t, "poison").unwrap(),
        RemoveOutcome::NotDeclared
    );
}

#[test]
fn multi_line_tuple_and_options() {
    let t = fixture("multiline_tuple");
    // Both lines of the tuple go.
    assert_eq!(
        list_of(&removed(&t, "phoenix_live_view")),
        "[\n      {:jason, \"~> 1.4\"},\n      # Test-only helpers.\n      {:plug, \"~> 1.16\", only: [:dev, :test], runtime: false},\n      {:telemetry, \"~> 1.0\"}\n    ]"
    );
    // Options are part of the element; the comment line above stays.
    assert_eq!(
        list_of(&removed(&t, "plug")),
        "[\n      {:jason, \"~> 1.4\"},\n      {:phoenix_live_view,\n       github: \"phoenixframework/phoenix_live_view\", branch: \"main\", override: true},\n      # Test-only helpers.\n      {:telemetry, \"~> 1.0\"}\n    ]"
    );
    let n = removed(&t, "telemetry");
    assert!(n.contains("runtime: false}\n    ]"), "{n}");
}

#[test]
fn trailing_comma_and_one_line_lists() {
    let t = fixture("trailing_comma");
    assert_eq!(
        list_of(&removed(&t, "plug")),
        "[\n      {:jason, \"~> 1.4\"},\n    ]"
    );
    assert_eq!(
        list_of(&removed(&t, "jason")),
        "[\n      {:plug, \"~> 1.16\"},\n    ]"
    );
    let t = fixture("one_line");
    assert_eq!(list_of(&removed(&t, "jason")), "[{:plug, \"~> 1.16\"}]");
    assert_eq!(list_of(&removed(&t, "plug")), "[{:jason, \"~> 1.4\"}]");
}

#[test]
fn umbrella_child_and_root() {
    let t = fixture("umbrella/apps/web");
    assert_eq!(
        list_of(&removed(&t, "plug")),
        "[\n      {:core, in_umbrella: true}\n    ]"
    );
    // The only element: an empty list, as `mix format` writes it.
    let t = fixture("umbrella/apps/core");
    let n = removed(&t, "jason");
    assert!(n.contains("  defp deps do\n    []\n  end"), "{n}");
    let t = fixture("umbrella");
    let n = removed(&t, "credo");
    assert!(n.contains("  defp deps do\n    []\n  end"), "{n}");
    // Not declared in the root.
    assert_eq!(plan_remove(&t, "plug").unwrap(), RemoveOutcome::NotDeclared);
    assert_eq!(
        plan_remove(&fixture("empty_deps"), "jason").unwrap(),
        RemoveOutcome::NotDeclared
    );
}

#[test]
fn non_literal_deps_show_the_declaration_and_never_edit() {
    for (name, reason) in [
        ("conditional", NotLiteral::Conditional),
        ("concatenated", NotLiteral::Concatenation),
        ("helper_built", NotLiteral::Concatenation),
    ] {
        let t = fixture(name);
        let RemoveOutcome::ManualOnly {
            reason: r,
            entries,
            candidates,
        } = plan_remove(&t, "jason").unwrap()
        else {
            panic!("{name}");
        };
        assert_eq!(r, ManualReason::NotLiteral(reason), "{name}");
        assert!(!entries.is_empty(), "{name}: the declaration is located");
        for e in &entries {
            assert!(t[e.span.bytes()].contains("jason"), "{name}");
        }
        assert!(!candidates.is_empty(), "{name}");
    }
    // `conditional` declares jason in both branches: both are shown.
    let RemoveOutcome::ManualOnly { entries, .. } =
        plan_remove(&fixture("conditional"), "jason").unwrap()
    else {
        panic!()
    };
    assert_eq!(entries.len(), 2);
}

const PROJECT: &str = "defmodule X.MixProject do\n  use Mix.Project\n\n  def project, do: [app: :x, deps: deps()]\n\n";

fn deps(list: &str) -> String {
    format!("{PROJECT}  defp deps do\n    {list}\n  end\nend\n")
}

#[test]
fn synthetic_layouts() {
    // One line, three elements: the middle one and its separator.
    let t = deps(r#"[{:a, "~> 1.0"}, {:b, "~> 1.0"}, {:c, "~> 1.0"}]"#);
    assert_eq!(
        list_of(&removed(&t, "b")),
        r#"[{:a, "~> 1.0"}, {:c, "~> 1.0"}]"#
    );
    assert_eq!(
        list_of(&removed(&t, "a")),
        r#"[{:b, "~> 1.0"}, {:c, "~> 1.0"}]"#
    );
    assert_eq!(
        list_of(&removed(&t, "c")),
        r#"[{:a, "~> 1.0"}, {:b, "~> 1.0"}]"#
    );
    // One line with a trailing comma; the only element of a one-line list.
    let t = deps(r#"[{:a, "~> 1.0"}, {:b, "~> 1.0"},]"#);
    assert_eq!(list_of(&removed(&t, "b")), r#"[{:a, "~> 1.0"},]"#);
    let t = deps(r#"[{:a, "~> 1.0"}]"#);
    assert_eq!(list_of(&removed(&t, "a")), "[]");

    // CRLF stays CRLF; tabs stay tabs.
    let t = deps("[\n      {:a, \"~> 1.0\"},\n      {:b, \"~> 1.0\"}\n    ]").replace('\n', "\r\n");
    let n = removed(&t, "b");
    assert!(n.contains("[\r\n      {:a, \"~> 1.0\"}\r\n    ]"), "{n:?}");
    assert!(!n.replace("\r\n", "").contains('\n'));
    let n = removed(&t, "a");
    assert!(n.contains("[\r\n      {:b, \"~> 1.0\"}\r\n    ]"), "{n:?}");
    let t = format!(
        "{PROJECT}\tdefp deps do\n\t\t[\n\t\t\t{{:a, \"~> 1.0\"}},\n\t\t\t{{:b, \"~> 1.0\"}}\n\t\t]\n\tend\nend\n"
    );
    assert!(removed(&t, "a").contains("\t\t[\n\t\t\t{:b, \"~> 1.0\"}\n\t\t]"));

    // A comment on the element's own line goes with it; one on the previous line stays.
    let t = deps("[\n      {:a, \"~> 1.0\"}, # web\n      {:b, \"~> 1.0\"} # json\n    ]");
    assert_eq!(
        list_of(&removed(&t, "b")),
        "[\n      {:a, \"~> 1.0\"} # web\n    ]"
    );
    assert_eq!(
        list_of(&removed(&t, "a")),
        "[\n      {:b, \"~> 1.0\"} # json\n    ]"
    );

    // `]` on the last element's line; `[` on the first element's line.
    let t = deps("[\n      {:a, \"~> 1.0\"},\n      {:b, \"~> 1.0\"}]");
    let n = removed(&t, "b");
    assert!(list_of(&n).starts_with("[\n      {:a, \"~> 1.0\"}"), "{n}");
    assert!(list_of(&n).ends_with(']'));
    let n = removed(&t, "a");
    assert_eq!(list_of(&n), "[\n      {:b, \"~> 1.0\"}]");
    let t = deps("[{:a, \"~> 1.0\"},\n     {:b, \"~> 1.0\"}]");
    assert_eq!(list_of(&removed(&t, "a")), "[{:b, \"~> 1.0\"}]");
    assert_eq!(list_of(&removed(&t, "b")), "[{:a, \"~> 1.0\"}]");

    // Mixed: two elements on one line, one on the next.
    let t = deps("[\n      {:a, \"~> 1.0\"}, {:b, \"~> 1.0\"},\n      {:c, \"~> 1.0\"}\n    ]");
    assert_eq!(
        list_of(&removed(&t, "b")),
        "[\n      {:a, \"~> 1.0\"},\n      {:c, \"~> 1.0\"}\n    ]"
    );

    // The only element with a comment left inside: the comment stays, the list stays open.
    let t = deps("[\n      # {:dep_from_hexpm, \"~> 0.3.0\"},\n      {:a, \"~> 1.0\"}\n    ]");
    assert_eq!(
        list_of(&removed(&t, "a")),
        "[\n      # {:dep_from_hexpm, \"~> 0.3.0\"},\n    ]"
    );

    // Inline `deps: [...]` and `defp deps, do: [...]`.
    let t = "defmodule X.MixProject do\n  use Mix.Project\n  def project, do: [app: :x, deps: [{:a, \"~> 1.0\"}]]\nend\n";
    assert!(removed(t, "a").contains("deps: []]"));
    let t = format!("{PROJECT}  defp deps, do: [{{:a, \"~> 1.0\"}}, {{:b, \"~> 1.0\"}}]\nend\n");
    assert!(removed(&t, "a").contains("do: [{:b, \"~> 1.0\"}]"));

    // By Hex package name when the app differs (`hex:`).
    let t = deps("[\n      {:eini, \"~> 1.0\", hex: :eini_beam},\n      {:b, \"~> 1.0\"}\n    ]");
    assert_eq!(
        list_of(&removed(&t, "eini_beam")),
        "[\n      {:b, \"~> 1.0\"}\n    ]"
    );
}

#[test]
fn uncertain_duplicate_and_invalid_requests_edit_nothing() {
    let t = deps("[\n      dep(:a),\n      {:b, \"~> 1.0\"}\n    ]");
    assert!(matches!(
        plan_remove(&t, "a").unwrap(),
        RemoveOutcome::ManualOnly {
            reason: ManualReason::Uncertain,
            ..
        }
    ));
    let t = deps("[\n      {:a, \"~> 1.0\"},\n      {:a, \"~> 2.0\"}\n    ]");
    let RemoveOutcome::ManualOnly {
        reason, entries, ..
    } = plan_remove(&t, "a").unwrap()
    else {
        panic!()
    };
    assert_eq!(reason, ManualReason::Duplicate);
    assert_eq!(entries.len(), 2);
    assert!(plan_remove(&t, "A\"; System.cmd").is_err());
    assert!(plan_remove(&t, "").is_err());
    // A syntax error in the list: never edited.
    let t = deps("[{:a, \"~> 1.0\"}, {:b, ]");
    assert!(matches!(
        plan_remove(&t, "a").unwrap(),
        RemoveOutcome::ManualOnly {
            reason: ManualReason::NotLiteral(NotLiteral::SyntaxError),
            ..
        }
    ));
}

#[test]
fn stale_plans_are_refused() {
    let t = fixture("simple");
    let RemoveOutcome::Edit { plan, .. } = plan_remove(&t, "jason").unwrap() else {
        panic!()
    };
    assert!(plan.apply_to(&format!("{t} ")).is_err());
}

proptest! {
    /// Any literal multi-line or one-line list: removing any element keeps every other
    /// element byte for byte and in order; adding then removing a dependency gives back the
    /// original text.
    #[test]
    fn removal_properties(
        names in proptest::collection::btree_set("[a-z][a-z0-9_]{0,8}", 1..7),
        pick in any::<prop::sample::Index>(),
        one_line in any::<bool>(),
        trailing in any::<bool>(),
        new in "[a-z][a-z0-9_]{0,8}",
    ) {
        let names: Vec<String> = names.into_iter().collect();
        let tuples: Vec<String> = names.iter().map(|n| format!("{{:{n}, \"~> 1.0\"}}")).collect();
        let list = if one_line {
            format!("[{}]", tuples.join(", "))
        } else {
            let mut s = String::from("[\n");
            for (i, t) in tuples.iter().enumerate() {
                let comma = if i + 1 < tuples.len() || trailing { "," } else { "" };
                s.push_str(&format!("      {t}{comma}\n"));
            }
            s.push_str("    ]");
            s
        };
        let text = deps(&list);
        let victim = &names[pick.index(names.len())];
        let n = removed(&text, victim);
        let order: Vec<String> = analyze(&n).entries.iter().filter_map(|e| e.name.clone()).collect();
        let expect: Vec<String> = names.iter().filter(|x| *x != victim).cloned().collect();
        prop_assert_eq!(order, expect);
        // Round trip: add `new` and remove it again (multi-line, sorted lists).
        let req = AddRequest::new(new.as_str(), "~> 2.0");
        if !one_line
            && !names.contains(&new)
            && let PlanOutcome::Edit(p) = plan_add(&text, &req).unwrap()
        {
            prop_assert_eq!(removed(&p.new_text, &new), text);
        }
    }
}
