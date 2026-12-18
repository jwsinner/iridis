//! C-12 acceptance on the spec §11.1 package fixtures (`fixtures/packages`, ADR 0183) plus
//! synthetic layouts: style-matching insertion into literal lists, routing to an existing
//! declaration, copy-only for non-literal deps, and preview == applied edit, through
//! ide-doc (the editor's undo-group path) and through the atomic disk write.

use std::path::{Path, PathBuf};

use ide_doc::DocStore;
use ide_hex::planner::{
    AddRequest, CopyReason, DepsShape, NotLiteral, Placement, PlanOutcome, analyze, default_target,
    mix_command, plan_add, targets,
};
use proptest::prelude::*;

fn fixture_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/packages")
        .join(name)
}

/// A fixture `mix.exs` with LF line endings (a Windows checkout may have converted them;
/// CRLF files are covered by `synthetic_layouts`).
fn fixture(name: &str) -> String {
    std::fs::read_to_string(fixture_path(name).join("mix.exs"))
        .unwrap()
        .replace("\r\n", "\n")
}

fn req(pkg: &str, r: &str) -> AddRequest {
    AddRequest::new(pkg, r)
}

/// Plans, checks every invariant, returns the new text.
fn edit(text: &str, r: &AddRequest) -> (String, Placement) {
    let PlanOutcome::Edit(p) = plan_add(text, r).unwrap() else {
        panic!("expected an edit, got {:?}", plan_add(text, r));
    };
    // Preview is byte-identical to the applied edit.
    assert_eq!(p.preview.after, p.new_text[p.preview.after_range.clone()]);
    let first = text
        .lines()
        .nth(p.preview.first_line as usize)
        .unwrap_or("");
    assert!(p.preview.before.starts_with(first.trim_end_matches('\r')));
    for r in &p.preview.inserted {
        assert!(
            p.preview.after[r.clone()].contains(p.tuple.as_str())
                || p.preview.after[r.clone()] == *","
        );
    }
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
    // The result is still a literal list with the new element and the old ones intact.
    let before = analyze(text);
    let after = analyze(&p.new_text);
    assert!(
        matches!(after.shape, DepsShape::Literal { .. }),
        "{:?}",
        after.shape
    );
    assert!(!after.has_errors || before.has_errors);
    assert_eq!(after.entries.len(), before.entries.len() + 1);
    let old: Vec<&str> = before
        .entries
        .iter()
        .map(|e| &text[e.span.bytes()])
        .collect();
    let kept: Vec<&str> = after
        .entries
        .iter()
        .map(|e| &p.new_text[e.span.bytes()])
        .filter(|t| *t != p.tuple)
        .collect();
    assert_eq!(old, kept);
    assert_eq!(after.declarations(&r.package).count(), 1);
    (p.new_text, p.placement)
}

#[test]
fn simple_sorted_insertion() {
    let t = fixture("simple");
    let (n, pl) = edit(&t, &req("mint", "~> 1.7"));
    assert_eq!(
        pl,
        Placement::Sorted {
            before: "plug".into()
        }
    );
    assert!(n.contains(
        "      {:jason, \"~> 1.4\"},\n      {:mint, \"~> 1.7\"},\n      {:plug, \"~> 1.16\"}\n    ]"
    ));
    let (n, pl) = edit(&t, &req("zzz", "~> 0.3.1"));
    assert_eq!(pl, Placement::Appended);
    assert!(n.contains("      {:plug, \"~> 1.16\"},\n      {:zzz, \"~> 0.3.1\"}\n    ]"));
    let (n, _) = edit(&t, &req("ash", "~> 3.0"));
    assert!(n.contains("    [\n      {:ash, \"~> 3.0\"},\n      {:jason, \"~> 1.4\"},"));
}

#[test]
fn empty_list_expands() {
    let t = fixture("empty_deps");
    let (n, pl) = edit(&t, &req("jason", "~> 1.4"));
    assert_eq!(pl, Placement::Empty);
    assert!(
        n.contains("  defp deps do\n    [\n      {:jason, \"~> 1.4\"}\n    ]\n  end"),
        "{n}"
    );
}

#[test]
fn comments_are_kept_and_commented_deps_are_not_declared() {
    let t = fixture("comments");
    // `poison` is only in a comment: it is added (after `plug`, keeping the order).
    let (n, _) = edit(&t, &req("poison", "~> 6.0"));
    assert!(
        n.contains("      {:plug, \"~> 1.16\"},\n      {:poison, \"~> 6.0\"}\n      # trailing"),
        "{n}"
    );
    // Before `plug`: above the comment line attached to it.
    let (n, _) = edit(&t, &req("mint", "~> 1.7"));
    assert!(n.contains(
        "      {:jason, \"~> 1.4\"},\n      {:mint, \"~> 1.7\"},\n      # {:poison, \"~> 6.0\"},"
    ), "{n}");
    // Appending keeps the trailing comment after the new last element.
    let (n, _) = edit(&t, &req("tesla", "~> 1.13"));
    assert!(n.contains(
        "      {:plug, \"~> 1.16\"},\n      {:tesla, \"~> 1.13\"}\n      # trailing comment after the last entry\n    ]"
    ), "{n}");
}

#[test]
fn trailing_comma_style_is_kept() {
    let t = fixture("trailing_comma");
    let (n, _) = edit(&t, &req("zzz", "~> 1.0"));
    assert!(n.contains("      {:plug, \"~> 1.16\"},\n      {:zzz, \"~> 1.0\"},\n    ]"));
    let (n, _) = edit(&t, &req("mint", "~> 1.7"));
    assert!(n.contains("      {:mint, \"~> 1.7\"},\n      {:plug, \"~> 1.16\"},\n    ]"));
}

#[test]
fn one_line_inline_list() {
    let t = fixture("one_line");
    let (n, _) = edit(&t, &req("mint", "~> 1.7"));
    assert!(n.contains(r#"deps: [{:jason, "~> 1.4"}, {:mint, "~> 1.7"}, {:plug, "~> 1.16"}]]"#));
    let (n, _) = edit(&t, &req("zzz", "~> 1.0"));
    assert!(n.contains(r#"deps: [{:jason, "~> 1.4"}, {:plug, "~> 1.16"}, {:zzz, "~> 1.0"}]]"#));
}

#[test]
fn declared_routes_to_the_declaration() {
    let t = fixture("declared");
    let PlanOutcome::Declared { entries } = plan_add(&t, &req("jason", "~> 1.4")).unwrap() else {
        panic!()
    };
    assert_eq!(entries.len(), 1);
    assert_eq!(
        &t[entries[0].span.bytes()],
        r#"{:jason, "~> 1.2", only: [:dev, :test]}"#
    );
    assert_eq!(entries[0].span.start.line, 10);
    // path:/git: deps count as declared too.
    assert!(matches!(
        plan_add(&t, &req("forked", "~> 1.0")).unwrap(),
        PlanOutcome::Declared { .. }
    ));
    // Unsorted list: appended.
    let (_, pl) = edit(&t, &req("mint", "~> 1.7"));
    assert_eq!(pl, Placement::Appended);
}

#[test]
fn non_literal_deps_are_never_edited() {
    for (name, reason, lists) in [
        ("conditional", NotLiteral::Conditional, 2),
        ("concatenated", NotLiteral::Concatenation, 2),
        ("helper_built", NotLiteral::Concatenation, 1),
    ] {
        let t = fixture(name);
        let out = plan_add(&t, &req("mint", "~> 1.7")).unwrap();
        let PlanOutcome::CopyOnly {
            tuple,
            reason: r,
            candidates,
        } = out
        else {
            panic!("{name}: {out:?}")
        };
        assert_eq!(tuple, r#"{:mint, "~> 1.7"}"#);
        assert_eq!(r, CopyReason::NotLiteral(reason), "{name}");
        assert_eq!(
            candidates.iter().filter(|c| c.is_list).count(),
            lists,
            "{name}: {candidates:?}"
        );
        for c in &candidates {
            assert!(c.span.end_byte as usize <= t.len());
        }
    }
    // Already declared in a branch: routed, not copied.
    let t = fixture("conditional");
    let PlanOutcome::Declared { entries } = plan_add(&t, &req("jason", "~> 1.4")).unwrap() else {
        panic!()
    };
    assert_eq!(entries.len(), 2);
    let t = fixture("helper_built");
    let PlanOutcome::Declared { entries } = plan_add(&t, &req("jason", "~> 1.4")).unwrap() else {
        panic!()
    };
    assert!(!entries[0].certain);
    let concatenated = fixture("concatenated");
    assert!(matches!(
        plan_add(&concatenated, &req("credo", "~> 1.7")).unwrap(),
        PlanOutcome::Declared { .. }
    ));
    // fixtures/parse/mix_not_literal.exs
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/parse/mix_not_literal.exs");
    let t = std::fs::read_to_string(p).unwrap().replace("\r\n", "\n");
    assert!(matches!(
        plan_add(&t, &req("mint", "~> 1.7")).unwrap(),
        PlanOutcome::CopyOnly { .. }
    ));
}

#[test]
fn conflicting_and_retired_fixtures_plan_normally() {
    // Resolution failures there need Hex (C-13); the planner only inserts.
    let (n, _) = edit(&fixture("conflicting"), &req("mint", "~> 1.7"));
    assert!(n.contains("{:mint, \"~> 1.7\"}"));
    let (_, pl) = edit(&fixture("retired"), &req("mint", "~> 1.7"));
    assert_eq!(pl, Placement::Appended); // `iridis_fixture_…` then `jason`: unsorted
}

#[test]
fn umbrella_targets_and_scope() {
    let root = ide_mix::trust::canonical_root(&fixture_path("umbrella")).unwrap();
    let model = ide_mix::project::files::detect(&root);
    let ts = targets(&model);
    let labels: Vec<(String, PathBuf)> = ts
        .iter()
        .map(|t| {
            (
                t.app.clone().unwrap_or_else(|| "<root>".into()),
                t.mix_exs.clone(),
            )
        })
        .collect();
    assert_eq!(
        labels,
        [
            ("<root>".to_owned(), root.join("mix.exs")),
            ("core".to_owned(), root.join("apps/core/mix.exs")),
            ("web".to_owned(), root.join("apps/web/mix.exs")),
        ]
    );
    // A runtime package: no default with two children unless a file in one is open.
    let runtime = req("mint", "~> 1.7");
    assert_eq!(default_target(&model, &ts, None, &runtime), None);
    let in_web = root.join("apps/web/lib/web.ex");
    assert_eq!(
        default_target(&model, &ts, Some(&in_web), &runtime),
        Some(2)
    );
    // Tooling (`runtime: false`) defaults to the root.
    let mut tooling = req("dialyxir", "~> 1.4");
    tooling.only = vec!["dev".into(), "test".into()];
    tooling.runtime = false;
    assert_eq!(default_target(&model, &ts, None, &tooling), Some(0));
    let (n, _) = edit(&fixture("umbrella"), &tooling);
    // The one-line list would pass 98 columns: laid out one element per line.
    assert!(n.contains(
        "  defp deps do\n    [\n      {:credo, \"~> 1.7\", only: [:dev, :test], runtime: false},\n      {:dialyxir, \"~> 1.4\", only: [:dev, :test], runtime: false}\n    ]\n  end"
    ), "{n}");
    // The chosen child: web's `{:core, in_umbrella: true}` list is sorted.
    let (n, _) = edit(&fixture("umbrella/apps/web"), &runtime);
    assert!(n.contains(
        "      {:core, in_umbrella: true},\n      {:mint, \"~> 1.7\"},\n      {:plug, \"~> 1.16\"}"
    ), "{n}");
    let (n, _) = edit(&fixture("umbrella/apps/core"), &runtime);
    assert!(
        n.contains(r#"[{:jason, "~> 1.4"}, {:mint, "~> 1.7"}]"#),
        "{n}"
    );
    // `mix deps.get` from the umbrella root.
    let cmd = mix_command(&model);
    assert_eq!(cmd.display(), "mix deps.get");
    assert_eq!(cmd.cwd, root);
}

#[test]
fn scope_options_and_app_names() {
    let t = fixture("simple");
    let mut r = req("mox", "~> 1.2");
    r.only = vec!["test".into()];
    let (n, _) = edit(&t, &r);
    assert!(n.contains("      {:mox, \"~> 1.2\", only: :test},\n      {:plug"));
    let mut r = req("credo", "~> 1.7");
    r.only = vec!["dev".into(), "test".into()];
    r.runtime = false;
    let (n, _) = edit(&t, &r);
    assert!(
        n.contains("{:credo, \"~> 1.7\", only: [:dev, :test], runtime: false},\n      {:jason")
    );
    // Package whose OTP app differs (hex.pm's snippet adds `hex:`).
    let mut r = req("eini_beam", "~> 2.2");
    r.app = Some("eini".into());
    let (n, _) = edit(&t, &r);
    assert!(n.contains("      {:eini, \"~> 2.2\", hex: :eini_beam},\n      {:jason"));
}

#[test]
fn invalid_requests_write_nothing() {
    let t = fixture("simple");
    for r in [
        req("Bad", "~> 1.0"),
        req("x\"}", "~> 1.0"),
        req("ok", "~> 1.0\"}, {:evil"),
        req("ok", "#{System.halt()}"),
        req("ok", ""),
    ] {
        assert!(plan_add(&t, &r).is_err(), "{r:?}");
    }
    let mut r = req("ok", "~> 1.0");
    r.only = vec!["dev, :x".into()];
    assert!(plan_add(&t, &r).is_err());
    r.only = vec!["dev".into(), "dev".into()];
    assert!(plan_add(&t, &r).is_err());
}

const PROJECT: &str = "defmodule X.MixProject do\n  use Mix.Project\n\n  def project, do: [app: :x, deps: deps()]\n\n";

#[test]
fn synthetic_layouts() {
    // `mix new` template: only comments.
    let t = format!(
        "{PROJECT}  defp deps do\n    [\n      # {{:dep_from_hexpm, \"~> 0.3.0\"}},\n      # {{:dep_from_git, git: \"https://github.com/elixir-lang/my_dep.git\", tag: \"0.1.0\"}}\n    ]\n  end\nend\n"
    );
    let (n, pl) = edit(&t, &req("jason", "~> 1.4"));
    assert_eq!(pl, Placement::Empty);
    assert!(
        n.contains("tag: \"0.1.0\"}\n      {:jason, \"~> 1.4\"}\n    ]"),
        "{n}"
    );

    // CRLF line endings stay CRLF.
    let t = format!("{PROJECT}  defp deps do\n    [\n      {{:a, \"~> 1.0\"}},\n      {{:b, \"~> 1.0\"}}\n    ]\n  end\nend\n")
        .replace('\n', "\r\n");
    let (n, _) = edit(&t, &req("c", "~> 1.0"));
    assert!(
        n.contains("{:b, \"~> 1.0\"},\r\n      {:c, \"~> 1.0\"}\r\n    ]"),
        "{n:?}"
    );
    assert!(!n.replace("\r\n", "").contains('\n'));

    // Tabs.
    let t =
        format!("{PROJECT}\tdefp deps do\n\t\t[\n\t\t\t{{:a, \"~> 1.0\"}}\n\t\t]\n\tend\nend\n");
    let (n, _) = edit(&t, &req("b", "~> 1.0"));
    assert!(
        n.contains("\t\t\t{:a, \"~> 1.0\"},\n\t\t\t{:b, \"~> 1.0\"}\n\t\t]"),
        "{n:?}"
    );
    let t = format!("{PROJECT}\tdefp deps do\n\t\t[]\n\tend\nend\n");
    let (n, _) = edit(&t, &req("b", "~> 1.0"));
    assert!(n.contains("\t\t[\n\t\t\t{:b, \"~> 1.0\"}\n\t\t]"), "{n:?}");

    // A comment on the last element's line stays with that element.
    let t = format!(
        "{PROJECT}  defp deps do\n    [\n      {{:b, \"~> 1.0\"}},\n      {{:a, \"~> 1.0\"}} # web\n    ]\n  end\nend\n"
    );
    let (n, _) = edit(&t, &req("c", "~> 1.0"));
    assert!(
        n.contains("      {:a, \"~> 1.0\"}, # web\n      {:c, \"~> 1.0\"}\n    ]"),
        "{n}"
    );

    // Padded tuples.
    let t = format!(
        "{PROJECT}  defp deps do\n    [\n      {{ :a, \"~> 1.0\" }},\n      {{ :c, \"~> 1.0\" }}\n    ]\n  end\nend\n"
    );
    let (n, _) = edit(&t, &req("b", "~> 1.0"));
    assert!(n.contains("      { :b, \"~> 1.0\" },\n      { :c"), "{n}");

    // `defp deps, do: [...]` and `deps: []` inline.
    let t = format!("{PROJECT}  defp deps, do: [{{:a, \"~> 1.0\"}}]\nend\n");
    let (n, _) = edit(&t, &req("b", "~> 1.0"));
    assert!(n.contains(r#"do: [{:a, "~> 1.0"}, {:b, "~> 1.0"}]"#), "{n}");
    let t = "defmodule X.MixProject do\n  use Mix.Project\n  def project, do: [app: :x, deps: []]\nend\n";
    let (n, _) = edit(t, &req("b", "~> 1.0"));
    assert!(n.contains(r#"deps: [{:b, "~> 1.0"}]]"#), "{n}");

    // Closing bracket on the last element's line.
    let t = format!(
        "{PROJECT}  defp deps do\n    [\n      {{:b, \"~> 1.0\"}},\n      {{:a, \"~> 1.0\"}}]\n  end\nend\n"
    );
    let (n, _) = edit(&t, &req("c", "~> 1.0"));
    assert!(
        n.contains("      {:a, \"~> 1.0\"},\n      {:c, \"~> 1.0\"}]"),
        "{n}"
    );

    // No `deps:` key: copy only, with project/0 highlighted.
    let t = "defmodule X.MixProject do\n  use Mix.Project\n  def project, do: [app: :x]\nend\n";
    let PlanOutcome::CopyOnly {
        reason, candidates, ..
    } = plan_add(t, &req("b", "~> 1.0")).unwrap()
    else {
        panic!()
    };
    assert_eq!(reason, CopyReason::NoDepsKey);
    assert_eq!(candidates.len(), 1);
}

#[test]
fn stale_plans_are_refused_and_disk_writes_keep_the_bom() {
    let t = fixture("simple");
    let PlanOutcome::Edit(p) = plan_add(&t, &req("mint", "~> 1.7")).unwrap() else {
        panic!()
    };
    assert!(p.apply_to(&format!("{t} ")).is_err());
    let d =
        PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("hex-plan-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let f = d.join("mix.exs");
    std::fs::write(&f, format!("\u{feff}{t}")).unwrap();
    let (len, hash) = p.apply_to_disk(&f).unwrap();
    let raw = std::fs::read(&f).unwrap();
    assert!(raw.starts_with(b"\xEF\xBB\xBF"));
    assert_eq!(&raw[3..], p.new_text.as_bytes());
    assert_eq!((len, hash), (raw.len() as u64, ide_doc::content_hash(&raw)));
    // A second apply sees the changed file and refuses.
    assert!(p.apply_to_disk(&f).is_err());
    let _ = std::fs::remove_dir_all(&d);
}

proptest! {
    /// Any literal multi-line or one-line list: the new element lands once, in sorted
    /// position when the list is sorted, and every old element is kept byte for byte.
    #[test]
    fn insertion_properties(
        names in proptest::collection::btree_set("[a-z][a-z0-9_]{0,8}", 0..7),
        shuffle in any::<bool>(),
        one_line in any::<bool>(),
        trailing in any::<bool>(),
        new in "[a-z][a-z0-9_]{0,8}",
    ) {
        prop_assume!(!names.contains(&new));
        let mut names: Vec<String> = names.into_iter().collect();
        if shuffle {
            names.reverse();
        }
        let tuples: Vec<String> = names.iter().map(|n| format!("{{:{n}, \"~> 1.0\"}}")).collect();
        let list = if one_line || tuples.is_empty() {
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
        let text = format!("{PROJECT}  defp deps do\n    {list}\n  end\nend\n");
        let (n, placement) = edit(&text, &req(&new, "~> 2.0"));
        let after = analyze(&n);
        let order: Vec<String> = after.entries.iter().filter_map(|e| e.name.clone()).collect();
        let sorted = names.len() >= 2 && names.windows(2).all(|w| w[0] <= w[1]);
        if sorted {
            let mut expect = names.clone();
            expect.push(new.clone());
            expect.sort();
            prop_assert_eq!(order, expect);
        } else {
            prop_assert_eq!(order.last(), Some(&new));
            prop_assert!(!matches!(placement, Placement::Sorted { .. }), "unsorted lists append");
        }
    }
}
