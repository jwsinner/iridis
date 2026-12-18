//! `Scanner::exunit_decls_into` (ticket D-01, ADR 0251): ExUnit tags, doctests and `use`
//! calls from the scanner's tokens.

use ide_index::{ExUnitDecl, ExUnitDeclKind, Scanner};

fn decls(src: &str) -> Vec<(ExUnitDeclKind, String, String, u32)> {
    let mut sc = Scanner::new();
    let _ = sc.scan(src.as_bytes());
    let mut out: Vec<ExUnitDecl> = Vec::new();
    sc.exunit_decls_into(src.as_bytes(), &mut out);
    out.iter()
        .map(|d| {
            (
                d.kind,
                src[d.span.bytes()].to_owned(),
                src[d.args.bytes()].to_owned(),
                d.span.start.line,
            )
        })
        .collect()
}

#[test]
fn tags_doctests_and_use() {
    let src = r#"defmodule FooTest do
  use ExUnit.Case, async: true
  @moduletag :integration
  doctest Foo
  doctest Foo.Bar, import: true

  describe "x" do
    @describetag timeout: 5_000
    @tag :slow
    @tag skip: "later",
         reason: [1, 2]
    test "a", do: assert(true)
  end

  @tag(:paren)
  test "b" do
    s = "@tag :not_a_tag"
    # @tag :comment
    ~s(@tag :sigil)
  end
end
"#;
    let d = decls(src);
    use ExUnitDeclKind::*;
    let got: Vec<(ExUnitDeclKind, &str, u32)> =
        d.iter().map(|(k, _, a, l)| (*k, a.as_str(), *l)).collect();
    assert_eq!(
        got,
        vec![
            (Use, "ExUnit.Case, async: true", 1),
            (ModuleTag, ":integration", 2),
            (Doctest, "Foo", 3),
            (Doctest, "Foo.Bar, import: true", 4),
            (DescribeTag, "timeout: 5_000", 7),
            (Tag, ":slow", 8),
            (Tag, "skip: \"later\",\n         reason: [1, 2]", 9),
            (Tag, "(:paren)", 14),
        ]
    );
    assert_eq!(d[6].1, "@tag skip: \"later\",\n         reason: [1, 2]");
}

#[test]
fn not_declarations() {
    // `doctest` and `use` mid-expression, attributes that are not tags, a bare `@tag`.
    let src = "x = doctest\nfoo(use)\n@tagged 1\n@tags [1]\n@doc \"@tag :x\"\n@tag\n";
    let d = decls(src);
    assert_eq!(d.len(), 1, "{d:?}");
    assert_eq!(d[0].0, ExUnitDeclKind::Tag);
    assert_eq!(d[0].2, "");
}

#[test]
fn repeated_calls_append_and_reuse_tokens() {
    let mut sc = Scanner::new();
    let a = b"@tag :a\n";
    let b = b"@moduletag :b\n@tag :c\n";
    let mut out = Vec::new();
    let _ = sc.scan(a);
    sc.exunit_decls_into(a, &mut out);
    let _ = sc.scan(b);
    sc.exunit_decls_into(b, &mut out);
    assert_eq!(out.len(), 3);
    // Mismatched bytes (shorter than the tokens) are refused, not misread.
    let mut none = Vec::new();
    sc.exunit_decls_into(b"@", &mut none);
    assert!(none.is_empty());
}
