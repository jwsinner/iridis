//! Breakpoint location: an editor line → the module the VM knows the code by (ADR 0533).
//!
//! The editor sets breakpoints by file and line; the engine takes a module and a line. The
//! module is the innermost `defmodule`/`defprotocol`/`defimpl` of the workspace index's
//! [`FileSymbols`] that spans the line, named as the compiler names it: nesting resolved
//! (`Outer.Inner`), `defimpl P, for: T` as `P.T`, with the `Elixir.` prefix. The VM's own
//! word on where that module was compiled from (the E-04 source link, ADR 0295) is checked
//! by the session after the breakpoint resolves.

use ide_index::{FileSymbols, ModuleKind, NONE};

/// The VM name (`Elixir.Shop.Catalog`) of the innermost module of `symbols` (extracted
/// from `src`) whose span contains the 1-based `line`; `None` outside every module.
pub fn module_at_line(src: &[u8], symbols: &FileSymbols, line: u32) -> Option<String> {
    let l0 = line.checked_sub(1)?;
    let mut best: Option<usize> = None;
    for (i, m) in symbols.modules.iter().enumerate() {
        if m.span.start.line <= l0 && l0 <= m.span.end.line {
            // Parents come before children (FileSymbols invariant): the last match is the
            // innermost.
            best = Some(i);
        }
    }
    let mut out = String::from("Elixir.");
    write_name(src, symbols, best?, &mut out, 0)?;
    Some(out)
}

/// Appends the full name of module `i` (without the prefix).
fn write_name(
    src: &[u8],
    symbols: &FileSymbols,
    i: usize,
    out: &mut String,
    depth: u32,
) -> Option<()> {
    // Nesting deeper than any real file is a malformed table.
    if depth > 64 {
        return None;
    }
    let m = symbols.modules.get(i)?;
    let written = std::str::from_utf8(src.get(m.name.bytes())?).ok()?;
    if written.is_empty() {
        return None;
    }
    match m.kind {
        ModuleKind::Impl => {
            out.push_str(written);
            match m.impl_for {
                Some(f) => {
                    let t = std::str::from_utf8(src.get(f.bytes())?).ok()?;
                    if !t.is_empty() {
                        out.push('.');
                        out.push_str(t);
                    }
                }
                // `defimpl P do ... end` inside a module: for the enclosing module.
                None if m.parent != NONE => {
                    out.push('.');
                    write_name(src, symbols, m.parent as usize, out, depth + 1)?;
                }
                None => {}
            }
        }
        ModuleKind::Module | ModuleKind::Protocol => {
            if m.parent != NONE {
                write_name(src, symbols, m.parent as usize, out, depth + 1)?;
                out.push('.');
            }
            out.push_str(written);
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ide_index::ParsedFile;

    fn at(src: &str, line: u32) -> Option<String> {
        let p = ParsedFile::new(src);
        module_at_line(src.as_bytes(), p.symbols(), line)
    }

    #[test]
    fn nested_modules_and_impls() {
        let src = "\
defmodule Shop.Catalog do
  def a, do: 1

  defmodule Inner do
    def b, do: 2
  end

  defimpl String.Chars do
    def to_string(_), do: \"x\"
  end
end

defimpl Inspect, for: Shop.Product do
  def inspect(_, _), do: \"p\"
end
";
        assert_eq!(at(src, 2).as_deref(), Some("Elixir.Shop.Catalog"));
        assert_eq!(at(src, 5).as_deref(), Some("Elixir.Shop.Catalog.Inner"));
        assert_eq!(at(src, 7).as_deref(), Some("Elixir.Shop.Catalog"));
        assert_eq!(
            at(src, 9).as_deref(),
            Some("Elixir.String.Chars.Shop.Catalog")
        );
        assert_eq!(
            at(src, 14).as_deref(),
            Some("Elixir.Inspect.Shop.Product")
        );
        assert_eq!(at(src, 12), None, "between modules");
        assert_eq!(at(src, 0), None);
    }
}
