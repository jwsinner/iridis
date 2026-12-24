//! Would `mix format` (no arguments) format this file? Its `.formatter.exs` `inputs`
//! (ELS-02, IEX-17, ADR 1086).
//!
//! Format on save must leave alone the files a project keeps out of `mix format`: vendored
//! code, generated files, `inputs: []`. Formatting a file explicitly (`mix format path`,
//! Format Document) formats it whatever the inputs say, so only format on save asks.
//!
//! The rules are `Mix.Tasks.Format`'s (Elixir 1.20): the `.formatter.exs` in the directory
//! `mix format` runs in lists `inputs` and `excludes` (patterns relative to its directory,
//! `Path.wildcard` with `match_dot: true`) and `subdirectories` (patterns of directories
//! that have their own `.formatter.exs`, read the same way, recursively; one without the
//! file is skipped). A file is formatted when some level's `inputs` match it and that
//! level's `excludes` do not.
//!
//! Read statically (a parse of small files, no BEAM): a `.formatter.exs` whose relevant
//! values are computed gives [`Verdict::Unknown`], and the caller formats as before.

use std::path::{Component, Path, PathBuf};

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};

use crate::project::files::formatter_exs;

/// Bound on `subdirectories` nesting followed (a cycle of links cannot loop).
const MAX_LEVELS: usize = 8;
/// `.formatter.exs` files larger than this are not read.
const MAX_SIZE: u64 = 256 * 1024;

/// Whether `mix format` would format a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Its inputs include it, or no `.formatter.exs` says which files to format.
    Included,
    /// The project's `.formatter.exs` (this one, at the top) leaves it out.
    Excluded(PathBuf),
    /// A `.formatter.exs` on the way computes its inputs: only running it would tell.
    Unknown(String),
}

/// Whether `mix format` run in `project` (the directory [`super::project_dir`] gives)
/// would format `file`. Reads `.formatter.exs` files only.
pub fn check(project: &Path, file: &Path) -> Verdict {
    let top = project.join(".formatter.exs");
    match level(project, file, 0) {
        Ok(None) => Verdict::Included,
        Ok(Some(true)) => Verdict::Included,
        Ok(Some(false)) => Verdict::Excluded(top),
        Err(why) => Verdict::Unknown(why),
    }
}

/// `None`: `dir` has no `.formatter.exs`, or one with neither `inputs` nor
/// `subdirectories` (no opinion). `Some(included)` otherwise.
fn level(dir: &Path, file: &Path, depth: usize) -> Result<Option<bool>, String> {
    let path = dir.join(".formatter.exs");
    let Ok(meta) = std::fs::metadata(&path) else {
        return Ok(None);
    };
    if !meta.is_file() {
        return Ok(None);
    }
    if meta.len() > MAX_SIZE {
        return Err(format!("{} is too large to read", path.display()));
    }
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let f = formatter_exs(&text).map_err(|why| format!("{}: {why}", path.display()))?;
    if f.inputs.is_none() && f.subdirectories.is_none() {
        return Ok(None);
    }
    let Some(rel) = relative(dir, file) else {
        return Ok(Some(false));
    };
    let inputs = set(f.inputs.as_deref().unwrap_or_default(), &path)?;
    let excludes = set(f.excludes.as_deref().unwrap_or_default(), &path)?;
    if inputs.is_match(&rel) && !excludes.is_match(&rel) {
        return Ok(Some(true));
    }
    let subs = f.subdirectories.unwrap_or_default();
    if subs.is_empty() || depth == MAX_LEVELS {
        return Ok(Some(false));
    }
    let subs = set(&subs, &path)?;
    // The file's ancestors below `dir` that a `subdirectories` pattern names.
    let mut a = file.parent();
    while let Some(d) = a {
        if d == dir || !d.starts_with(dir) {
            break;
        }
        if let Some(r) = relative(dir, d)
            && subs.is_match(&r)
            && level(d, file, depth + 1)? == Some(true)
        {
            return Ok(Some(true));
        }
        a = d.parent();
    }
    Ok(Some(false))
}

/// `path` below `dir` with `/` separators, or `None` if it is not below it.
fn relative(dir: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(dir).ok()?;
    let mut out = String::new();
    for c in rel.components() {
        let Component::Normal(c) = c else { return None };
        if !out.is_empty() {
            out.push('/');
        }
        out.push_str(c.to_str()?);
    }
    Some(out)
}

/// `Path.wildcard` patterns as one matcher: `*` stays within a component, `**` crosses
/// them, `{a,b}`, `?` and `[a-z]` as in Elixir. A pattern leaving the directory (`../x`,
/// an absolute path) cannot be matched statically.
fn set(patterns: &[String], from: &Path) -> Result<GlobSet, String> {
    let mut b = GlobSetBuilder::new();
    for p in patterns {
        let p = p.strip_prefix("./").unwrap_or(p);
        if p.starts_with('/') || p.starts_with("..") || p.contains("/../") || p.contains(':') {
            return Err(format!(
                "{}: the pattern `{p}` leaves its directory",
                from.display()
            ));
        }
        let g = GlobBuilder::new(p)
            .literal_separator(true)
            .build()
            .map_err(|e| format!("{}: {e}", from.display()))?;
        b.add(g);
    }
    b.build().map_err(|e| format!("{}: {e}", from.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    #[test]
    fn inputs_excludes_and_umbrella_subdirectories() {
        let t = TempDir::new("fmt-inputs");
        let root = t.path();
        t.write(
            ".formatter.exs",
            "# Used by \"mix format\"\n[\n  import_deps: [:ecto],\n  inputs: [\"{mix,.formatter}.exs\", \"{config,lib,test}/**/*.{ex,exs}\"],\n  excludes: [\"lib/generated/**\"],\n  subdirectories: [\"apps/*\", \"priv/*/migrations\"]\n]\n",
        );
        t.write("apps/web/.formatter.exs", "[inputs: [\"lib/**/*.ex\"]]");
        t.write("apps/none/.formatter.exs", "[inputs: []]");
        t.write(
            "priv/repo/migrations/.formatter.exs",
            "[inputs: [\"*.exs\"]]",
        );
        let v = |rel: &str| check(root, &root.join(rel));
        assert_eq!(v("mix.exs"), Verdict::Included);
        assert_eq!(v(".formatter.exs"), Verdict::Included);
        assert_eq!(v("lib/a.ex"), Verdict::Included);
        assert_eq!(v("lib/deep/er/a.ex"), Verdict::Included);
        assert_eq!(v("test/a_test.exs"), Verdict::Included);
        let out = Verdict::Excluded(root.join(".formatter.exs"));
        assert_eq!(v("priv/legacy.ex"), out);
        assert_eq!(v("lib/generated/schema.ex"), out);
        assert_eq!(v("vendor/lib/a.ex"), out);
        assert_eq!(v("config/x/y.txt"), out);
        // An umbrella app's own inputs, relative to it.
        assert_eq!(v("apps/web/lib/web.ex"), Verdict::Included);
        assert_eq!(v("apps/web/test/web_test.exs"), out);
        assert_eq!(v("apps/none/lib/none.ex"), out);
        // A subdirectory without .formatter.exs contributes nothing.
        assert_eq!(v("apps/bare/lib/bare.ex"), out);
        assert_eq!(v("priv/repo/migrations/1_init.exs"), Verdict::Included);
    }

    #[test]
    fn no_opinion_and_computed_inputs() {
        let t = TempDir::new("fmt-inputs-none");
        let root = t.path();
        // No .formatter.exs: `mix format <file>` formats it.
        assert_eq!(check(root, &root.join("lib/a.ex")), Verdict::Included);
        // Neither inputs nor subdirectories: no opinion.
        t.write(".formatter.exs", "[line_length: 120]");
        assert_eq!(check(root, &root.join("lib/a.ex")), Verdict::Included);
        // `inputs: []`: nothing is formatted by `mix format`.
        t.write(".formatter.exs", "[inputs: []]");
        assert_eq!(
            check(root, &root.join("lib/a.ex")),
            Verdict::Excluded(root.join(".formatter.exs"))
        );
        // Attributes and variables are fine when the values are literal.
        t.write(
            ".formatter.exs",
            "locals = [field: 2]\n[locals_without_parens: locals, inputs: [\"lib/*.ex\"]]",
        );
        assert_eq!(check(root, &root.join("lib/a.ex")), Verdict::Included);
        // `*` stays within a component.
        assert_eq!(
            check(root, &root.join("lib/sub/a.ex")),
            Verdict::Excluded(root.join(".formatter.exs"))
        );
        for computed in [
            "[inputs: Path.wildcard(\"lib/**\")]",
            "[inputs: [\"lib/#{x}.ex\"]]",
            "opts = [inputs: [\"lib/*.ex\"]]\nopts",
            "[inputs: [\"../shared/*.ex\"]]",
        ] {
            t.write(".formatter.exs", computed);
            assert!(
                matches!(check(root, &root.join("lib/a.ex")), Verdict::Unknown(_)),
                "{computed}"
            );
        }
    }
}
