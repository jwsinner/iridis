use super::*;
use crate::testutil::TempDir;

fn golden(name: &str) -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/golden")
            .join(name),
    )
    .unwrap()
}

#[test]
fn golden_library() {
    let root = Path::new("/w/library");
    let m = parse(&golden("probe-library-dev.json"), root).unwrap();
    assert_eq!(m.origin, Origin::Probed);
    assert!(!m.is_provisional());
    assert!(!m.umbrella);
    assert_eq!(m.apps.len(), 1);
    let a = &m.apps[0];
    assert_eq!(a.name, "sample_bank");
    assert_eq!(a.dir, root);
    assert_eq!(a.version.as_deref(), Some("0.1.0"));
    assert_eq!(a.source_paths, ["lib"]);
    assert_eq!(a.erlang_paths, ["src"]);
    assert_eq!(a.test_paths, ["test"]);
    let names: Vec<_> = a.deps.iter().map(|d| d.name.as_str()).collect();
    assert_eq!(names, ["ex_doc", "dialyxir", "credo"]);
    assert_eq!(a.deps[0].requirement.as_deref(), Some("~> 0.34"));
    assert_eq!(a.deps[0].options.only, ["dev"]);
    assert_eq!(a.deps[0].options.runtime, Some(false));
    let p = m.probe.as_ref().unwrap();
    assert_eq!(p.schema, SCHEMA);
    assert_eq!(p.mix_env, "dev");
    assert_eq!(p.project_module, "SampleBank.MixProject");
    assert_eq!(p.build_path, root.join("_build/dev"));
    assert_eq!(p.deps_path, root.join("deps"));
    assert_eq!(p.lockfile, root.join("mix.lock"));
    assert_eq!(p.config_path, root.join("config/config.exs"));
    assert_eq!(p.environments, ["dev"]);
    assert!(p.warnings.is_empty());
}

#[test]
fn golden_umbrella() {
    let root = Path::new("/w/umbrella");
    let m = parse(&golden("probe-umbrella-test.json"), root).unwrap();
    assert!(m.umbrella);
    assert_eq!(m.apps_path.as_deref(), Some("apps"));
    let names: Vec<_> = m.apps.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["ledger", "notify"]);
    assert_eq!(m.apps[1].dir, root.join("apps/notify"));
    // MIX_ENV=test: the helper's test clause, exactly (not the provisional union).
    assert_eq!(m.apps[1].source_paths, ["lib", "test/support"]);
    assert!(m.apps[1].paths_exact);
    assert!(m.apps[1].deps[0].options.in_umbrella);
    let p = m.probe.as_ref().unwrap();
    assert_eq!(p.mix_env, "test");
    assert_eq!(p.build_path, root.join("_build/test"));
    assert!(p.root_deps.is_empty());
}

#[test]
fn project_errors_and_schema() {
    let root = Path::new("/w");
    let e = parse(
        br#"{"schema":1,"ok":false,"elixir":"1.20.5","otp":"29","eval_us":5,
            "error":{"kind":"exception","message":"boom from mix.exs","detail":"mix.exs:2"}}"#,
        root,
    )
    .unwrap_err();
    assert_eq!(
        e,
        ProbeError::Project {
            kind: "exception".into(),
            message: "boom from mix.exs".into(),
            detail: "mix.exs:2".into()
        }
    );
    assert_eq!(
        e.to_string(),
        "Mix could not load the project: boom from mix.exs"
    );
    assert_eq!(e.detail(), "mix.exs:2");

    assert_eq!(
        parse(br#"{"schema":2,"ok":true,"whatever":[]}"#, root).unwrap_err(),
        ProbeError::Schema(2)
    );
    assert!(matches!(
        parse(b"noise {\"ok\":true}", root),
        Err(ProbeError::Malformed(_))
    ));
    assert!(matches!(
        parse(br#"{"ok":true}"#, root),
        Err(ProbeError::Malformed(_))
    ));
}

#[test]
fn additive_fields_and_odd_deps() {
    let json = br#"{"schema":1,"ok":true,"elixir":"1.19.7","otp":"28","eval_us":1500,
        "mix_env":"dev","umbrella":false,"future_field":{"x":1},
        "apps":[{"name":"a","path":".","new_app_field":true,
            "deps":[{"invalid":"{:a}"},
                    {"name":"b","requirement":null,"options":{"only":["dev","test"],
                     "tag":{"expr":"\"v1\""},"manager":{"expr":":rebar3"},"targets":["host"]}}]}],
        "build_path":"_build/dev","deps_path":"ABS/elsewhere/deps"}"#;
    // Mix writes absolute paths with forward slashes on every OS.
    let abs = if cfg!(windows) { "C:" } else { "" };
    let json = String::from_utf8_lossy(json).replace("ABS", abs);
    let m = parse(json.as_bytes(), Path::new("/w")).unwrap();
    let a = &m.apps[0];
    assert_eq!(a.deps.len(), 1);
    let o = &a.deps[0].options;
    assert_eq!(o.only, ["dev", "test"]);
    assert_eq!(
        o.other,
        [
            ("manager".to_owned(), ":rebar3".to_owned()),
            ("tag".to_owned(), "\"v1\"".to_owned()),
            ("targets".to_owned(), "[\"host\"]".to_owned()),
        ]
    );
    let p = m.probe.as_ref().unwrap();
    assert_eq!(p.warnings, ["deps entry not understood: {:a}"]);
    let want: PathBuf = [
        format!("{abs}{}", std::path::MAIN_SEPARATOR).as_str(),
        "elsewhere",
        "deps",
    ]
    .iter()
    .collect();
    assert_eq!(p.deps_path, want, "absolute kept");
    assert_eq!(p.deps_path.to_str(), want.to_str(), "native separators");
    assert_eq!(p.eval, Duration::from_micros(1500));
    assert_eq!(
        a.test_paths,
        Vec::<String>::new(),
        "missing lists are empty"
    );
}

#[test]
fn script_installs_once_content_addressed() {
    let t = TempDir::new("probe-install");
    let dir = t.path().join("cache/probe");
    let p = install(&dir).unwrap();
    assert_eq!(p.file_name().unwrap().to_str().unwrap(), script_file_name());
    assert!(script_file_name().starts_with("project_probe-s1-"));
    assert_eq!(std::fs::read_to_string(&p).unwrap(), SCRIPT);
    let mtime = std::fs::metadata(&p).unwrap().modified().unwrap();
    assert_eq!(install(&dir).unwrap(), p);
    assert_eq!(std::fs::metadata(&p).unwrap().modified().unwrap(), mtime);
    let entries = std::fs::read_dir(&dir).unwrap().count();
    assert_eq!(entries, 1, "no temp files left");
}

#[test]
fn script_contract() {
    // The script writes the schema this side reads, uses only the standard library and
    // never compiles or starts the project.
    assert!(SCRIPT.contains(&format!("\n    schema = {SCHEMA}\n")));
    assert!(SCRIPT.contains("defmodule IridisProjectProbe do"));
    assert!(RUN.contains("IridisProjectProbe.main"));
    for code in [RUN, COMPILE_AND_RUN] {
        for c in ['"', '%', '!', '^', '&', '|', '<', '>', '\n', '\r', '\''] {
            assert!(!code.contains(c), "-e code contains {c:?}: {code}");
        }
    }
    assert!(SCRIPT.contains("Mix.Project.in_project"));
    for banned in [
        "Mix.Task.run",
        "Mix.Tasks.Compile",
        "Code.require_file",
        "Mix.install",
        "Jason",
    ] {
        assert!(
            !SCRIPT.contains(banned),
            "probe script must not use {banned}"
        );
    }
}

#[test]
fn untrusted_toolchain_is_refused_without_spawning() {
    let t = TempDir::new("probe-untrusted");
    let proj = t.mkdir("p");
    let mut store = crate::TrustStore::in_memory();
    let tok = store.trust(&proj, None).unwrap();
    let sup = Supervisor::new();
    // A toolchain resolved for the project without trust.
    let tc = crate::resolve(&sup, &crate::Request::untrusted(&proj));
    assert_eq!(
        run(&sup, &tok, &tc, &ProbeOptions::default()).unwrap_err(),
        ProbeError::Untrusted
    );
    // A toolchain resolved with another project's token.
    let other = t.mkdir("q");
    let tok_q = store.trust(&other, None).unwrap();
    let mut req = crate::Request::trusted(&tok_q);
    req.method = crate::MethodConfig::Explicit(Default::default());
    req.login_shell = crate::LoginShell::Never;
    let tc_q = crate::resolve(&sup, &req);
    assert_eq!(
        run(&sup, &tok, &tc_q, &ProbeOptions::default()).unwrap_err(),
        ProbeError::Untrusted
    );
    assert_eq!(sup.spawn_attempts(), 0);
}
