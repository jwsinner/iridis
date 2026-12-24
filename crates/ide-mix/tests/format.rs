//! C-07 `mix format` fallback (the runner script) against a real Mix: the right `.formatter.exs` in umbrella
//! subdirectories, `import_deps` and a plugin from a (local, path) dependency, clear errors
//! for a syntax error, a missing dependency and an uncompiled plugin, and nothing run for an
//! untrusted project. No network: the dependency is a path dependency written by the test.
//!
//! Ignored by default (needs Elixir 1.18+ on `PATH`):
//!
//! ```sh
//! . ~/.local/iridis-toolchains/env.sh
//! IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-mix --test format -- --ignored --nocapture
//! ```

use std::path::{Path, PathBuf};
use std::time::Duration;

use ide_mix::format::{FormatError, TIMEOUT, mix_format};
use ide_mix::toolchain::{LoginShell, MethodConfig, Request, resolve};
use ide_mix::{Toolchain, TrustStore, TrustedProject};
use ide_proc::Supervisor;

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn enabled() -> bool {
    let on = std::env::var("IRIDIS_ELIXIR_TESTS").is_ok_and(|v| v == "1");
    if !on {
        eprintln!("skipped: set IRIDIS_ELIXIR_TESTS=1 with a toolchain on PATH");
    }
    on
}

fn temp(tag: &str) -> Dir {
    let d = std::env::temp_dir().join(format!("iridis-format-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    Dir(d.canonicalize().unwrap())
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let dst = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            if matches!(e.file_name().to_str(), Some("_build" | "deps")) {
                continue;
            }
            copy_dir(&e.path(), &dst);
        } else {
            std::fs::copy(e.path(), dst).unwrap();
        }
    }
}

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn trusted(root: &Path) -> (Supervisor, TrustStore, TrustedProject, Toolchain) {
    let sup = Supervisor::new();
    let mut store = TrustStore::in_memory();
    let token = store.trust(root, None).unwrap();
    let mut req = Request::trusted(&token);
    req.method = MethodConfig::Inherited;
    req.login_shell = LoginShell::Never;
    let tc = resolve(&sup, &req);
    assert!(tc.is_usable(), "{}", tc.diagnostic_text());
    (sup, store, token, tc)
}

/// What `mix format <rel>` in `dir` makes of `text` (the reference the runner must match).
fn reference(
    sup: &Supervisor,
    token: &TrustedProject,
    tc: &Toolchain,
    dir: &Path,
    rel: &str,
    text: &str,
) -> String {
    let path = dir.join(rel);
    write(dir, rel, text);
    let mix = tc.command(ide_mix::ToolKind::Mix).unwrap();
    let mut p = token
        .spawn(
            sup,
            &mix.args(["format", rel])
                .cwd(dir)
                .stdout(ide_proc::StdioMode::Null)
                .stderr(ide_proc::StdioMode::Null),
        )
        .unwrap();
    assert_eq!(
        p.wait_timeout(Duration::from_secs(60)).unwrap(),
        Some(ide_proc::ExitInfo::Code(0))
    );
    let out = std::fs::read_to_string(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    out
}

const LONG: &str = "defmodule X do\n  def a(x), do: Enum.map([1111111111, 2222222222, 3333333333, 4444444444, 5555555555, 6666666666], &(&1 + x))\nend\n";

#[test]
#[ignore = "needs Elixir on PATH (IRIDIS_ELIXIR_TESTS=1)"]
fn umbrella_subdirectories_pick_their_formatter() {
    if !enabled() {
        return;
    }
    let d = temp("umbrella");
    copy_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/umbrella"),
        &d.0,
    );
    let (sup, _store, token, tc) = trusted(&d.0);
    // apps/notify/.formatter.exs has line_length: 100, so the list fits on one line;
    // apps/ledger's default 98 splits it. Both through the umbrella root's
    // `subdirectories: ["apps/*"]`.
    let notify = d.0.join("apps/notify/lib/notify/extra.ex");
    let ledger = d.0.join("apps/ledger/lib/ledger/extra.ex");
    let n = mix_format(&sup, &token, &tc, &notify, LONG.into(), TIMEOUT).unwrap();
    let l = mix_format(&sup, &token, &tc, &ledger, LONG.into(), TIMEOUT).unwrap();
    eprintln!("umbrella: notify {:?}, ledger {:?}", n.elapsed, l.elapsed);
    assert!(
        n.text.contains("[1_111_111_111, 2_222_222_222, 3_333_333_333, 4_444_444_444, 5_555_555_555, 6_666_666_666],"),
        "{}",
        n.text
    );
    assert!(
        l.text.contains("[\n          1_111_111_111,\n"),
        "{}",
        l.text
    );
    // The file does not need to exist on disk (an unsaved new file).
    assert!(!notify.exists());
    // Exactly what `mix format` does to the same file.
    for (rel, got) in [
        ("apps/notify/lib/notify/extra.ex", &n.text),
        ("apps/ledger/lib/ledger/extra.ex", &l.text),
    ] {
        assert_eq!(&reference(&sup, &token, &tc, &d.0, rel, LONG), got, "{rel}");
    }
    // Already formatted: the same text back.
    let again = mix_format(&sup, &token, &tc, &notify, n.text.clone(), TIMEOUT).unwrap();
    assert_eq!(again.text, n.text);
    // Formatting never wrote the file and never compiled.
    assert!(!d.0.join("_build/dev/lib/notify/ebin").exists());
}

/// A project with a path dependency that exports `locals_without_parens` and provides a
/// formatter plugin (sigil `~Q` and extension `.dsl`, both upper-cased).
fn plugin_project(d: &Path) {
    write(
        d,
        "mix.exs",
        "defmodule App.MixProject do\n  use Mix.Project\n  def project, do: [app: :app, version: \"0.1.0\", deps: [{:fmt_dsl, path: \"vendor/fmt_dsl\"}]]\nend\n",
    );
    write(
        d,
        ".formatter.exs",
        "[\n  import_deps: [:fmt_dsl],\n  plugins: [FmtDsl.Plugin],\n  inputs: [\"{mix,.formatter}.exs\", \"lib/**/*.{ex,exs,dsl}\"]\n]\n",
    );
    write(
        d,
        "vendor/fmt_dsl/mix.exs",
        "defmodule FmtDsl.MixProject do\n  use Mix.Project\n  def project, do: [app: :fmt_dsl, version: \"0.1.0\"]\nend\n",
    );
    write(
        d,
        "vendor/fmt_dsl/.formatter.exs",
        "[export: [locals_without_parens: [field: 2]], inputs: []]\n",
    );
    write(
        d,
        "vendor/fmt_dsl/lib/plugin.ex",
        "defmodule FmtDsl.Plugin do\n  @behaviour Mix.Tasks.Format\n  def features(_opts), do: [sigils: [:Q], extensions: [\".dsl\"]]\n  def format(contents, _opts), do: String.upcase(contents)\nend\n",
    );
}

#[test]
#[ignore = "needs Elixir on PATH (IRIDIS_ELIXIR_TESTS=1)"]
fn import_deps_and_plugins_from_dependencies() {
    if !enabled() {
        return;
    }
    let d = temp("plugin");
    plugin_project(&d.0);
    let (sup, _store, token, tc) = trusted(&d.0);
    let file = d.0.join("lib/schema.ex");
    let src = "defmodule S do\n  field :a,   :b\n  def q, do: ~Q\"abc\"\nend\n";

    // The plugin's dependency is not compiled yet: formatting never compiles, it says so.
    let e = mix_format(&sup, &token, &tc, &file, src.into(), TIMEOUT).unwrap_err();
    eprintln!("not compiled: {e}");
    assert!(
        matches!(&e, FormatError::PluginNotCompiled { plugins } if plugins == &["FmtDsl.Plugin"]),
        "{e:?}"
    );
    assert!(
        !d.0.join("_build/dev/lib/fmt_dsl").exists(),
        "formatting compiled"
    );

    // Compile the dependency (as the user's Mix: Compile would), then format.
    let mix = tc.command(ide_mix::ToolKind::Mix).unwrap();
    let mut p = token
        .spawn(
            &sup,
            &mix.args(["deps.compile"])
                .cwd(&d.0)
                .stdout(ide_proc::StdioMode::Null)
                .stderr(ide_proc::StdioMode::Null),
        )
        .unwrap();
    assert_eq!(
        p.wait_timeout(Duration::from_secs(120)).unwrap(),
        Some(ide_proc::ExitInfo::Code(0))
    );

    let f = mix_format(&sup, &token, &tc, &file, src.into(), TIMEOUT).unwrap();
    eprintln!("import_deps + plugin: {:?}", f.elapsed);
    // import_deps: `field` stays without parentheses; the plugin formats the sigil.
    assert_eq!(
        f.text,
        "defmodule S do\n  field :a, :b\n  def q, do: ~Q\"ABC\"\nend\n"
    );
    assert_eq!(
        reference(&sup, &token, &tc, &d.0, "lib/schema.ex", src),
        f.text
    );
    // The plugin's own extension.
    let f = mix_format(
        &sup,
        &token,
        &tc,
        &d.0.join("lib/x.dsl"),
        "hello".into(),
        TIMEOUT,
    )
    .unwrap();
    assert_eq!(f.text, "HELLO");
    // A file the plugin does not claim and that is not Elixir comes back unchanged.
    let f = mix_format(
        &sup,
        &token,
        &tc,
        &d.0.join("lib/x.txt"),
        "a  b".into(),
        TIMEOUT,
    )
    .unwrap();
    assert_eq!(f.text, "a  b");
}

#[test]
#[ignore = "needs Elixir on PATH (IRIDIS_ELIXIR_TESTS=1)"]
fn errors_leave_nothing_to_apply() {
    if !enabled() {
        return;
    }
    let d = temp("errors");
    write(
        &d.0,
        "mix.exs",
        "defmodule E.MixProject do\n  use Mix.Project\n  def project, do: [app: :e, version: \"0.1.0\"]\nend\n",
    );
    write(&d.0, ".formatter.exs", "[inputs: [\"lib/**/*.ex\"]]\n");
    let (sup, _store, token, tc) = trusted(&d.0);
    let file = d.0.join("lib/e.ex");

    let e = mix_format(
        &sup,
        &token,
        &tc,
        &file,
        "defmodule E do\n  def a(x do\nend\n".into(),
        TIMEOUT,
    )
    .unwrap_err();
    eprintln!("syntax: {e}");
    assert!(
        matches!(&e, FormatError::Syntax { line: Some(2), message, .. } if message.contains("missing terminator")),
        "{e:?}"
    );
    assert!(e.output().contains("missing terminator"), "{e:?}");

    // import_deps naming a dependency that is not there.
    write(
        &d.0,
        ".formatter.exs",
        "[import_deps: [:absent_dep], inputs: [\"lib/**/*.ex\"]]\n",
    );
    let e = mix_format(&sup, &token, &tc, &file, "x = 1\n".into(), TIMEOUT).unwrap_err();
    eprintln!("missing dep: {e}");
    assert!(
        matches!(&e, FormatError::MissingDependency { dep, .. } if dep == "absent_dep"),
        "{e:?}"
    );

    // A broken .formatter.exs: the error, with Mix's output.
    write(&d.0, ".formatter.exs", "[inputs: \n");
    let e = mix_format(&sup, &token, &tc, &file, "x = 1\n".into(), TIMEOUT).unwrap_err();
    eprintln!("broken config: {e}");
    assert!(
        matches!(&e, FormatError::Failed { message, .. } if message.contains(".formatter.exs")),
        "{e:?}"
    );

    // A deadline that cannot be met stops the process.
    write(&d.0, ".formatter.exs", "[inputs: [\"lib/**/*.ex\"]]\n");
    let e = mix_format(
        &sup,
        &token,
        &tc,
        &file,
        "x = 1\n".into(),
        Duration::from_millis(1),
    )
    .unwrap_err();
    assert!(matches!(e, FormatError::TimedOut(_)), "{e:?}");
    // Every process it started is over (the stopped one included).
    assert!(
        sup.audit()
            .iter()
            .all(|r| !matches!(r.state, ide_proc::JobState::Running))
    );
}

#[test]
fn untrusted_runs_nothing() {
    let d = temp("untrusted");
    write(&d.0, "mix.exs", "");
    let sup = Supervisor::new();
    let tc = resolve(&sup, &Request::untrusted(&d.0));
    let before = sup.spawn_attempts();
    // A token for another folder does not cover this one.
    let other = temp("other");
    let mut store = TrustStore::in_memory();
    let token = store.trust(&other.0, None).unwrap();
    let e = mix_format(
        &sup,
        &token,
        &tc,
        &d.0.join("lib/a.ex"),
        "x".into(),
        TIMEOUT,
    )
    .unwrap_err();
    assert_eq!(e, FormatError::Untrusted);
    assert_eq!(sup.spawn_attempts(), before);
}

/// ELS-02, IEX-17 (ADR 1086): `inputs::check` agrees with what `mix format` (no arguments)
/// formats: plain inputs with `excludes`, an umbrella's per-app inputs, and `inputs: []`.
#[test]
#[ignore = "needs Elixir on PATH (IRIDIS_ELIXIR_TESTS=1)"]
fn inputs_agree_with_mix_format() {
    use ide_mix::format::inputs::{Verdict, check};
    if !enabled() {
        return;
    }
    const MESSY: &str = "defmodule  X do\ndef a(  x ),do:   x\nend\n";
    let mix = |name: &str| {
        format!(
            "defmodule {name}.MixProject do\n  use Mix.Project\n  def project, do: [app: :{}, version: \"0.1.0\"]\nend\n",
            name.to_lowercase()
        )
    };
    let d = temp("inputs");
    let flat = d.0.join("flat");
    write(&flat, "mix.exs", &mix("Flat"));
    write(
        &flat,
        ".formatter.exs",
        "[inputs: [\"lib/**/*.ex\"], excludes: [\"lib/generated/*.ex\"]]\n",
    );
    let umb = d.0.join("umb");
    write(
        &umb,
        "mix.exs",
        "defmodule Umb.MixProject do\n  use Mix.Project\n  def project, do: [apps_path: \"apps\", version: \"0.1.0\"]\nend\n",
    );
    write(
        &umb,
        ".formatter.exs",
        "[inputs: [\"mix.exs\", \"config/*.exs\"], subdirectories: [\"apps/*\"]]\n",
    );
    write(&umb, "apps/web/mix.exs", &mix("Web"));
    write(
        &umb,
        "apps/web/.formatter.exs",
        "[inputs: [\"lib/**/*.ex\"]]\n",
    );
    let none = d.0.join("none");
    write(&none, "mix.exs", &mix("None"));
    write(&none, ".formatter.exs", "[inputs: []]\n");
    let files = [
        (&flat, "lib/a.ex"),
        (&flat, "lib/deep/b.ex"),
        (&flat, "lib/generated/c.ex"),
        (&flat, "priv/legacy.ex"),
        (&umb, "apps/web/lib/web.ex"),
        (&umb, "apps/web/priv/legacy.ex"),
        (&umb, "lib/stray.ex"),
        (&none, "lib/a.ex"),
    ];
    for (root, rel) in files {
        write(root, rel, MESSY);
    }
    for root in [&flat, &umb, &none] {
        let (sup, _store, token, tc) = trusted(root);
        let mixc = tc.command(ide_mix::ToolKind::Mix).unwrap();
        let mut p = token
            .spawn(
                &sup,
                &mixc
                    .args(["format"])
                    .cwd(root)
                    .env("HEX_OFFLINE", "1")
                    .stdout(ide_proc::StdioMode::Null)
                    .stderr(ide_proc::StdioMode::Null),
            )
            .unwrap();
        // `inputs: []` makes `mix format` fail ("Expected one or more files"): it formats
        // nothing either way.
        p.wait_timeout(Duration::from_secs(120)).unwrap().unwrap();
    }
    for (root, rel) in files {
        let path = root.join(rel);
        let formatted = std::fs::read_to_string(&path).unwrap() != MESSY;
        let v = check(root, &path);
        eprintln!("{}: mix format {formatted}, check {v:?}", path.display());
        assert!(!matches!(v, Verdict::Unknown(_)), "{v:?}");
        assert_eq!(
            formatted,
            v == Verdict::Included,
            "{rel} in {}",
            root.display()
        );
    }
}
