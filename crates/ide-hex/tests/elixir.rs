//! Checks against a real Elixir/OTP toolchain on `PATH`: installed-dependency docs through
//! `Code.fetch_docs` (trusted only; nothing spawns untrusted), the requirement grammar
//! against `Version.parse_requirement/1`, and that insertions into `mix format`ted
//! fixtures stay formatted.
//!
//! Skipped unless `IRIDIS_ELIXIR_TESTS=1`:
//!
//! ```sh
//! . ~/.local/iridis-toolchains/env.sh
//! IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-hex --test elixir -- --nocapture
//! ```

use std::path::{Path, PathBuf};
use std::time::Duration;

use ide_hex::docs::{DocText, DocsError, InstalledDocsRequest, fetch_installed_docs};
use ide_hex::planner::{AddRequest, PlanOutcome, plan_add};
use ide_hex::version::Requirement;
use ide_mix::toolchain::{LoginShell, MethodConfig, Request, resolve};
use ide_mix::{ToolKind, Toolchain, TrustStore, TrustedProject};
use ide_proc::{ExitInfo, StdioMode, Supervisor};

fn enabled() -> bool {
    let on = std::env::var("IRIDIS_ELIXIR_TESTS").is_ok_and(|v| v == "1");
    if !on {
        eprintln!("skipped: set IRIDIS_ELIXIR_TESTS=1 with Elixir on PATH");
    }
    on
}

fn tmp(tag: &str) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("hex-elixir-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    ide_mix::trust::canonical_root(&d).unwrap()
}

fn trusted(root: &Path) -> (Supervisor, TrustedProject, Toolchain) {
    let sup = Supervisor::new();
    let mut store = TrustStore::in_memory();
    let token = store.trust(root, None).unwrap();
    let mut req = Request::trusted(&token);
    req.method = MethodConfig::Inherited;
    req.login_shell = LoginShell::Never;
    let tc = resolve(&sup, &req);
    assert!(tc.is_usable(), "{}", tc.diagnostic_text());
    (sup, token, tc)
}

/// Runs `elixir -e script args…` through the token; returns stdout.
fn elixir(
    sup: &Supervisor,
    token: &TrustedProject,
    tc: &Toolchain,
    script: &str,
    args: &[&str],
) -> String {
    let spec = tc
        .command(ToolKind::Elixir)
        .unwrap()
        .args(["-e", script])
        .args(args)
        .cwd(token.root())
        .stdin(StdioMode::Null)
        .stdout(StdioMode::Piped)
        .stderr(StdioMode::Inherit);
    let mut p = token.spawn(sup, &spec).unwrap();
    let mut out = String::new();
    std::io::Read::read_to_string(&mut p.take_stdout().unwrap(), &mut out).unwrap();
    assert_eq!(
        p.wait_timeout(Duration::from_secs(60)).unwrap(),
        Some(ExitInfo::Code(0))
    );
    out
}

#[test]
fn installed_docs_trusted_only() {
    if !enabled() {
        return;
    }
    let root = tmp("docs");
    std::fs::create_dir_all(root.join("lib")).unwrap();
    std::fs::write(
        root.join("lib/demo.ex"),
        r#"defmodule Demo do
  @moduledoc """
  A demo. See `hi/1`, [Other](Demo.Other.html) and <script>alert(1)</script>.
  """
  @doc "Says hi to `name`."
  @doc since: "1.2.0"
  def hi(name), do: "hi #{name}"
  @doc false
  def hidden, do: :ok
  @deprecated "use hi/1"
  def old, do: :ok
end
defmodule Demo.Other do
end
"#,
    )
    .unwrap();
    let ebin = root.join("_build/dev/lib/demo/ebin");
    std::fs::create_dir_all(&ebin).unwrap();

    // Untrusted: the toolchain hands out no command and nothing is spawned.
    let sup = Supervisor::new();
    let untrusted = resolve(&sup, &Request::untrusted(&root));
    let other = TrustStore::in_memory().trust(&root, None).unwrap();
    let r = fetch_installed_docs(&sup, &other, &untrusted, &InstalledDocsRequest::new(&ebin));
    assert_eq!(r, Err(DocsError::Untrusted));
    assert_eq!(sup.spawn_attempts(), 0);

    let (sup, token, tc) = trusted(&root);
    elixir(
        &sup,
        &token,
        &tc,
        "[src, out] = System.argv(); {:ok, _, _} = Kernel.ParallelCompiler.compile_to_path([src], out)",
        &["lib/demo.ex", ebin.to_str().unwrap()],
    );
    // A directory outside the project is refused.
    let outside = InstalledDocsRequest::new(std::env::temp_dir());
    assert_eq!(
        fetch_installed_docs(&sup, &token, &tc, &outside),
        Err(DocsError::Untrusted)
    );

    let mut req = InstalledDocsRequest::new(&ebin);
    req.package = Some(("demo".into(), "1.2.3".into()));
    let docs = fetch_installed_docs(&sup, &token, &tc, &req).unwrap();
    eprintln!("fetch_installed_docs: {:?}", docs.elapsed);
    let names: Vec<&str> = docs.modules.iter().map(|m| m.module.as_str()).collect();
    assert_eq!(names, ["Demo", "Demo.Other"]);
    let demo = &docs.modules[0];
    let DocText::Markdown(md) = &demo.moduledoc else {
        panic!("{:?}", demo.moduledoc)
    };
    assert_eq!(md.dropped_html, 2, "{md:?}");
    let text = md.to_markdown();
    assert!(
        text.contains("https://demo.hexdocs.pm/1.2.3/Demo.Other.html"),
        "{text}"
    );
    assert!(!text.contains("<script"));
    let hi = demo.entries.iter().find(|e| e.name == "hi").unwrap();
    assert_eq!((hi.kind.as_str(), hi.arity), ("function", 1));
    assert_eq!(hi.signature, ["hi(name)"]);
    assert_eq!(hi.since.as_deref(), Some("1.2.0"));
    let hidden = demo.entries.iter().find(|e| e.name == "hidden").unwrap();
    assert_eq!(hidden.doc, DocText::Hidden);
    let old = demo.entries.iter().find(|e| e.name == "old").unwrap();
    assert_eq!(old.deprecated.as_deref(), Some("use hi/1"));
    assert_eq!(docs.modules[1].moduledoc, DocText::None);

    // Revoked: refused.
    let mut store = TrustStore::in_memory();
    let t2 = store.trust(&root, None).unwrap();
    let mut rq = Request::trusted(&t2);
    rq.method = MethodConfig::Inherited;
    rq.login_shell = LoginShell::Never;
    let tc2 = resolve(&sup, &rq);
    store.revoke(&root).unwrap();
    let before = sup.spawn_attempts();
    assert_eq!(
        fetch_installed_docs(&sup, &t2, &tc2, &req),
        Err(DocsError::Untrusted)
    );
    assert_eq!(sup.spawn_attempts(), before);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn requirement_grammar_matches_elixir() {
    if !enabled() {
        return;
    }
    let root = tmp("req");
    let (sup, token, tc) = trusted(&root);
    let inputs = [
        "~> 1.0",
        "~> 1",
        ">= 1.0",
        "1.0.0",
        "== 1.0.0",
        ">= 1.0.0 and < 2.0.0",
        "~> 1.0 or ~> 2.0",
        "~>1.0",
        "~> 1.0.0-rc.1",
        "> 1.0.0+build",
        "!= 1.0.0",
        "=~ 1.0",
        "~> 1.0 and",
        "",
        " ~> 1.0 ",
        ">= 01.0.0",
        "~> 1.0-rc",
        "< 2.0.0-0",
        "<= 1.2.3",
        "1.0",
        "~> 1.2.3.4",
        "and",
        "~> 1.0 or",
        "~> 0.40.5",
        "1.0.0 or 2.0.0",
        "> 1.0.0 and",
    ];
    let script = "for r <- System.argv(), do: IO.puts(if match?({:ok, _}, Version.parse_requirement(r)), do: \"ok\", else: \"err\")";
    let out = elixir(&sup, &token, &tc, script, &inputs);
    let elixir_says: Vec<&str> = out.lines().collect();
    assert_eq!(elixir_says.len(), inputs.len());
    for (i, r) in inputs.iter().enumerate() {
        let ours = if Requirement::parse(r).is_ok() {
            "ok"
        } else {
            "err"
        };
        assert_eq!(ours, elixir_says[i], "requirement {r:?}");
    }
    // Matching, for a few pairs.
    let pairs = [
        ("~> 1.4", "1.9.0"),
        ("~> 1.4", "2.0.0"),
        ("~> 0.40.5", "0.40.9"),
        ("~> 0.40.5", "0.41.0"),
        ("~> 1.4", "1.5.0-alpha.2"),
        ("~> 1.5.0-alpha.1", "1.5.0-alpha.2"),
        (">= 1.14.0 and < 2.0.0", "1.20.6"),
        ("~> 2.1.3-dev", "2.2.0-rc.0"),
        ("< 2.0.0", "2.0.0-rc.1"),
        ("<= 2.0.0", "1.0.0-rc.1"),
        ("> 1.0.0", "2.0.0-rc.1"),
        (">= 1.0.0", "2.0.0-rc.1"),
        ("== 2.0.0-rc.1", "2.0.0-rc.1"),
        ("~> 1.0-rc", "1.5.0-rc.1"),
        (">= 1.0.0-rc.1 and < 3.0.0", "1.5.0-rc.1"),
        ("< 2.0.0 and > 1.0.0", "1.5.0-rc.1"),
        ("~> 1.2.3", "1.2.9"),
        ("~> 1.2.3", "1.3.0"),
        ("1.0.0 or 2.0.0", "2.0.0"),
        ("~> 1.0", "1.0.0+build.7"),
    ];
    let args: Vec<String> = pairs
        .iter()
        .flat_map(|(r, v)| [r.to_string(), v.to_string()])
        .collect();
    let argv: Vec<&str> = args.iter().map(String::as_str).collect();
    let script = "System.argv() |> Enum.chunk_every(2) |> Enum.each(fn [r, v] -> IO.puts(Version.match?(v, r, allow_pre: false)) end)";
    let out = elixir(&sup, &token, &tc, script, &argv);
    for ((r, v), e) in pairs.iter().zip(out.lines()) {
        let ours = Requirement::parse(r)
            .unwrap()
            .matches(&ide_hex::Version::parse(v).unwrap());
        assert_eq!(ours.to_string(), e, "{v} in {r}");
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn insertions_keep_formatted_files_formatted() {
    if !enabled() {
        return;
    }
    let root = tmp("fmt");
    let (sup, token, tc) = trusted(&root);
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/packages");
    let mut checked = 0;
    for name in [
        "simple",
        "comments",
        "declared",
        "empty_deps",
        "umbrella",
        "umbrella/apps/web",
        "umbrella/apps/core",
    ] {
        let text = std::fs::read_to_string(fixtures.join(name).join("mix.exs"))
            .unwrap()
            .replace("\r\n", "\n");
        for (pkg, only, runtime) in [
            ("mint", vec![], true),
            ("zzz", vec!["dev", "test"], false),
            ("ash", vec!["test"], true),
        ] {
            let mut r = AddRequest::new(pkg, "~> 1.0");
            r.only = only.iter().map(|s| s.to_string()).collect();
            r.runtime = runtime;
            let PlanOutcome::Edit(p) = plan_add(&text, &r).unwrap() else {
                panic!("{name}")
            };
            let f = root.join(format!("{}-{pkg}.exs", name.replace('/', "_")));
            std::fs::write(&f, &p.new_text).unwrap();
            // Formatted before and after: `Code.format_string!/1` leaves both unchanged.
            let script = "[f] = System.argv(); s = File.read!(f); IO.puts(IO.iodata_to_binary([Code.format_string!(s), \"\\n\"]) == s)";
            let fmt_before = {
                let g = root.join("orig.exs");
                std::fs::write(&g, &text).unwrap();
                elixir(&sup, &token, &tc, script, &[g.to_str().unwrap()])
            };
            assert_eq!(fmt_before.trim(), "true", "{name} is formatted");
            let after = elixir(&sup, &token, &tc, script, &[f.to_str().unwrap()]);
            assert_eq!(
                after.trim(),
                "true",
                "{name} + {pkg} stays formatted:\n{}",
                p.new_text
            );
            checked += 1;
        }
    }
    eprintln!("{checked} insertions stay mix-formatted");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn removals_keep_formatted_files_formatted() {
    if !enabled() {
        return;
    }
    let root = tmp("fmt-remove");
    let (sup, token, tc) = trusted(&root);
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/packages");
    let script = "[f] = System.argv(); s = File.read!(f); IO.puts(IO.iodata_to_binary([Code.format_string!(s), \"\\n\"]) == s)";
    let mut checked = 0;
    for name in [
        "simple",
        "comments",
        "declared",
        "multiline_tuple",
        "umbrella",
        "umbrella/apps/web",
        "umbrella/apps/core",
    ] {
        let text = std::fs::read_to_string(fixtures.join(name).join("mix.exs"))
            .unwrap()
            .replace("\r\n", "\n");
        let g = root.join("orig.exs");
        std::fs::write(&g, &text).unwrap();
        let before = elixir(&sup, &token, &tc, script, &[g.to_str().unwrap()]);
        assert_eq!(before.trim(), "true", "{name} is formatted");
        let analysis = ide_hex::planner::analyze(&text);
        for e in &analysis.entries {
            let dep = e.name.clone().unwrap();
            let ide_hex::RemoveOutcome::Edit { plan, .. } =
                ide_hex::plan_remove(&text, &dep).unwrap()
            else {
                panic!("{name} - {dep}")
            };
            let f = root.join(format!("{}-{dep}.exs", name.replace('/', "_")));
            std::fs::write(&f, &plan.new_text).unwrap();
            let after = elixir(&sup, &token, &tc, script, &[f.to_str().unwrap()]);
            assert_eq!(
                after.trim(),
                "true",
                "{name} - {dep} stays formatted:\n{}",
                plan.new_text
            );
            checked += 1;
        }
    }
    eprintln!("{checked} removals stay mix-formatted");
    let _ = std::fs::remove_dir_all(&root);
}
