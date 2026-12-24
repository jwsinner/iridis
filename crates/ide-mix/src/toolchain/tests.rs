//! Resolution tests with fake installations in temp directories (no real toolchain needed).

use super::*;
use crate::testutil::TempDir;

fn env_with_path(t: &TempDir, dirs: &[&Path]) -> HostEnv {
    HostEnv::from_vars([
        (
            "PATH",
            std::env::join_paths(dirs.iter().map(|d| d.to_path_buf())).unwrap(),
        ),
        ("HOME", t.path().join("home").into_os_string()),
        ("MISE_DATA_DIR", t.path().join("mise").into_os_string()),
        ("ASDF_DATA_DIR", t.path().join("asdf").into_os_string()),
        ("XDG_CONFIG_HOME", t.path().join("config").into_os_string()),
    ])
}

fn req(t: &TempDir, project: Option<&Path>, trust: Trust, dirs: &[&Path]) -> Request {
    let mut r = Request::new(project, trust);
    r.env = env_with_path(t, dirs);
    r.login_shell = LoginShell::Never;
    r.timeout = Duration::from_secs(10);
    r
}

fn kinds(tc: &Toolchain) -> Vec<ProblemKind> {
    tc.problems.iter().map(|p| p.kind.clone()).collect()
}

#[cfg(unix)]
fn probe_line(elixir: &str, otp: &str, built: &str, root: &Path) -> String {
    let major = otp.split('.').next().unwrap();
    format!(
        "IRIDIS-PROBE-1\t{elixir}\t{major}\t{built}\t16.4.0.9\t{otp}\t{}\ttrue",
        root.display()
    )
}

#[test]
fn untrusted_reads_files_and_spawns_nothing() {
    let t = TempDir::new("tc-untrusted");
    let otp = t.fake_otp("otp", "28.5.0.10", "16.4.0.9");
    let ex = t.fake_elixir("elixir", "1.19.7", None);
    let proj = t.mkdir("proj");
    let sup = Supervisor::new();
    let tc = resolve(&sup, &req(&t, Some(&proj), Trust::Untrusted, &[&ex, &otp]));
    assert_eq!(sup.spawn_attempts(), 0);
    assert_eq!(tc.spawned, 0);
    let e = tc.elixir.as_ref().unwrap();
    assert_eq!(e.method, Method::Inherited);
    assert_eq!(e.path.parent().unwrap(), ex);
    assert!(tc.mix.is_some() && tc.iex.is_some() && tc.erl.is_some());
    assert_eq!(tc.versions.source, VersionSource::Static);
    assert_eq!(tc.versions.elixir.as_ref().unwrap().to_string(), "1.19.7");
    assert_eq!(tc.versions.otp.as_ref().unwrap().full, "28.5.0.10");
    assert_eq!(tc.versions.erts.as_deref(), Some("16.4.0.9"));
    assert_eq!(tc.versions.elixir_otp, None);
    assert_eq!(
        tc.window.clone(),
        WindowStatus::Inside(crate::window::WINDOW[2])
    );
    assert_eq!(kinds(&tc), vec![ProblemKind::StaticOnly]);
    assert!(tc.is_usable());
    assert_eq!(tc.summary(), "Elixir 1.19.7 · OTP 28.5.0.10");
    // Toolchain commands get the resolved bin dirs first on PATH.
    let path = &tc.env.iter().find(|(k, _)| k == "PATH").unwrap().1;
    let dirs: Vec<PathBuf> = std::env::split_paths(path).collect();
    assert_eq!(&dirs[..2], &[ex.clone(), otp.clone()]);
    let text = tc.diagnostic_text();
    assert!(text.contains("trust: untrusted"), "{text}");
    assert!(
        text.contains("window: elixir-1.19/otp-28 (supported)"),
        "{text}"
    );
}

#[test]
fn not_found_reports_each_tool() {
    let t = TempDir::new("tc-none");
    let empty = t.mkdir("empty");
    let tc = resolve(
        &Supervisor::new(),
        &req(&t, None, Trust::NoProject, &[&empty]),
    );
    let k = kinds(&tc);
    for kind in [ToolKind::Elixir, ToolKind::Mix, ToolKind::Erl] {
        assert!(k.contains(&ProblemKind::NotFound(kind)), "{k:?}");
    }
    assert_eq!(tc.window, WindowStatus::Unknown);
    assert_eq!(tc.summary(), "Elixir not found");
    assert!(!tc.is_usable());
    assert_eq!(ElixirProbe::from_toolchain(&tc), ElixirProbe::NotFound);
    assert!(tc.problems[0].diagnostic().starts_with("[error]"));
}

#[test]
fn outside_window_is_an_error_with_a_reason() {
    let t = TempDir::new("tc-old");
    let otp = t.fake_otp("otp", "27.3.4.21", "15.2.7.16");
    let ex = t.fake_elixir("elixir", "1.18.4", None);
    let tc = resolve(
        &Supervisor::new(),
        &req(&t, None, Trust::Untrusted, &[&ex, &otp]),
    );
    let WindowStatus::Outside { reason } = &tc.window else {
        panic!("{:?}", tc.window)
    };
    assert!(reason.contains("Elixir 1.18 is older"), "{reason}");
    let p = &tc.problems[0];
    assert_eq!(p.kind, ProblemKind::OutsideWindow);
    assert_eq!(p.severity, Severity::Error);
    assert!(p.message.contains("fallback mode"), "{}", p.message);
    assert!(p.fix.as_ref().unwrap().contains("Elixir 1.20 on OTP 29"));
    assert_eq!(tc.summary(), "Elixir 1.18.4 · OTP 27.3.4.21 (unsupported)");
}

#[cfg(unix)]
#[test]
fn trusted_probe_reports_runtime_facts() {
    let t = TempDir::new("tc-probe");
    let otp = t.fake_otp("otp", "28.5.0.10", "16.4.0.9");
    let root = otp.parent().unwrap().to_owned();
    let ex = t.fake_elixir(
        "elixir",
        "1.20.5",
        Some(&probe_line("1.20.5", "28.5.0.10", "27", &root)),
    );
    let sup = Supervisor::new();
    let tc = resolve(&sup, &req(&t, None, Trust::NoProject, &[&ex, &otp]));
    assert_eq!(sup.spawn_attempts(), 1);
    // The probe ran with the resolved PATH and in a neutral directory.
    let audit = sup.audit();
    let rec = &audit.records()[0];
    assert_eq!(rec.argv[1], "-e");
    assert!(rec.env_names.iter().any(|n| n == "PATH"));
    assert_eq!(tc.versions.source, VersionSource::Runtime);
    assert_eq!(tc.versions.elixir_otp, Some(27));
    assert_eq!(tc.versions.json, Some(true));
    assert!(tc.window.is_inside());
    let p = tc
        .problems
        .iter()
        .find(|p| matches!(p.kind, ProblemKind::OtpMismatch { .. }))
        .unwrap();
    assert_eq!(p.severity, Severity::Warning);
    assert!(
        p.message
            .contains("compiled with OTP 27 but runs on OTP 28"),
        "{}",
        p.message
    );
    assert!(tc.is_usable());
    assert_eq!(
        ElixirProbe::from_toolchain(&tc),
        ElixirProbe::Found {
            path: ex.join("elixir"),
            version: "1.20.5".into(),
            otp: Some("28.5.0.10".into())
        }
    );
}

#[cfg(unix)]
#[test]
fn newer_compiled_with_is_an_error_and_broken_elixir_is_reported() {
    let t = TempDir::new("tc-probe2");
    let otp = t.fake_otp("otp", "27.3.4.21", "15.2.7.16");
    let root = otp.parent().unwrap().to_owned();
    let ex = t.fake_elixir(
        "elixir",
        "1.19.7",
        Some(&probe_line("1.19.7", "27.3.4.21", "28", &root)),
    );
    let tc = resolve(
        &Supervisor::new(),
        &req(&t, None, Trust::NoProject, &[&ex, &otp]),
    );
    let p = &tc.problems[0];
    assert!(matches!(
        p.kind,
        ProblemKind::OtpMismatch {
            compiled_with: 28,
            running: 27
        }
    ));
    assert_eq!(p.severity, Severity::Error);

    let bad = t.fake_elixir("bad", "1.19.7", Some("not a probe line"));
    let tc = resolve(
        &Supervisor::new(),
        &req(&t, None, Trust::NoProject, &[&bad, &otp]),
    );
    assert_eq!(tc.problems[0].kind, ProblemKind::Broken(ToolKind::Elixir));
    assert!(tc.problems[0].detail.contains("not a probe line"));
    assert!(matches!(
        ElixirProbe::from_toolchain(&tc),
        ElixirProbe::Broken { .. }
    ));
    assert_eq!(tc.summary(), "Elixir 1.19.7 · OTP 27.3.4.21 (not working)");
}

#[test]
fn mise_declaration_resolves_install_dirs_statically() {
    let t = TempDir::new("tc-mise");
    let ex = t.fake_elixir("mise/installs/elixir/1.19.7-otp-28", "1.19.7", None);
    let otp = t.fake_otp("mise/installs/erlang/28.5.0.10", "28.5.0.10", "16.4.0.9");
    let proj = t.mkdir("proj");
    t.write(
        "proj/mise.toml",
        "[tools]\nelixir = \"1.19\"\nerlang = \"28\"\n",
    );
    let other = t.fake_elixir("usr", "1.20.5", None);
    let sup = Supervisor::new();
    let tc = resolve(&sup, &req(&t, Some(&proj), Trust::Untrusted, &[&other]));
    assert_eq!(sup.spawn_attempts(), 0);
    let e = tc.elixir.as_ref().unwrap();
    assert_eq!(e.method, Method::Manager(Manager::Mise));
    assert_eq!(e.path.parent().unwrap(), ex);
    assert_eq!(
        e.declared_by.as_deref(),
        Some(proj.join("mise.toml").as_path())
    );
    assert_eq!(
        tc.mix.as_ref().unwrap().method,
        Method::Manager(Manager::Mise)
    );
    assert_eq!(tc.erl.as_ref().unwrap().path.parent().unwrap(), otp);
    let m = tc.manager.as_ref().unwrap();
    assert_eq!((m.manager, m.ran), (Manager::Mise, false));
    assert!(tc.window.is_inside());
    assert_eq!(kinds(&tc), vec![ProblemKind::StaticOnly]);
}

#[test]
fn declared_but_missing() {
    let t = TempDir::new("tc-missing");
    let proj = t.mkdir("proj");
    t.write("proj/.tool-versions", "elixir 1.17.3-otp-27\nerlang 27.0\n");
    let empty = t.mkdir("empty");
    // No manager executable and no installs: the manager is missing.
    let tc = resolve(
        &Supervisor::new(),
        &req(&t, Some(&proj), Trust::Untrusted, &[&empty]),
    );
    assert!(
        kinds(&tc).contains(&ProblemKind::ManagerMissing(Manager::Mise)),
        "{:?}",
        kinds(&tc)
    );
    // With an asdf installs directory, the missing version itself is reported.
    t.fake_elixir("asdf/installs/elixir/1.19.7-otp-28", "1.19.7", None);
    let tc = resolve(
        &Supervisor::new(),
        &req(&t, Some(&proj), Trust::Untrusted, &[&empty]),
    );
    let k = kinds(&tc);
    assert!(
        k.contains(&ProblemKind::DeclaredNotInstalled(ToolName::Elixir)),
        "{k:?}"
    );
    assert!(
        k.contains(&ProblemKind::DeclaredNotInstalled(ToolName::Erlang)),
        "{k:?}"
    );
    let p = tc
        .problems
        .iter()
        .find(|p| p.kind == ProblemKind::DeclaredNotInstalled(ToolName::Elixir))
        .unwrap();
    assert_eq!(p.fix.as_deref(), Some("Run `asdf install` in the project."));
    // Not found is not reported twice for the same tool.
    assert!(
        !k.contains(&ProblemKind::NotFound(ToolKind::Elixir)),
        "{k:?}"
    );
}

#[cfg(unix)]
#[test]
fn asdf_shim_on_path_is_resolved_statically() {
    let t = TempDir::new("tc-shim");
    let ex = t.fake_elixir("asdf/installs/elixir/1.19.7-otp-28", "1.19.7", None);
    let otp = t.fake_otp("asdf/installs/erlang/27.3.4.21", "27.3.4.21", "15.2.7.16");
    let shims = t.mkdir("asdf/shims");
    for tool in ["elixir", "mix", "iex", "erl"] {
        t.write_exec(
            &format!("asdf/shims/{tool}"),
            &format!("#!/usr/bin/env bash\nexec asdf exec \"{tool}\" \"$@\"\n"),
        );
    }
    let proj = t.mkdir("proj");
    t.write(
        "proj/.tool-versions",
        "elixir 1.19.7-otp-28\nerlang 27.3.4.21\n",
    );
    let mut r = req(&t, Some(&proj), Trust::Untrusted, &[&shims]);
    r.method = MethodConfig::Inherited;
    let tc = resolve(&Supervisor::new(), &r);
    let e = tc.elixir.as_ref().unwrap();
    assert_eq!(e.shim, Some(Shim::Manager(Manager::Asdf)));
    assert_eq!(e.found, shims.join("elixir"));
    assert_eq!(e.path, ex.join("elixir"));
    assert_eq!(tc.erl.as_ref().unwrap().path, otp.join("erl"));
    assert_eq!(tc.versions.otp.as_ref().unwrap().major, 27);
    assert!(tc.window.is_inside());
    assert!(tc.diagnostic_text().contains("via asdf shim"));
}

#[test]
fn inherited_toolchain_differs_from_declaration() {
    let t = TempDir::new("tc-mismatch");
    let otp = t.fake_otp("otp", "29.2", "17.1.3");
    let ex = t.fake_elixir("elixir", "1.20.5", None);
    let proj = t.mkdir("proj");
    t.write("proj/.tool-versions", "elixir 1.19\n");
    let mut r = req(&t, Some(&proj), Trust::Untrusted, &[&ex, &otp]);
    r.method = MethodConfig::Inherited;
    let tc = resolve(&Supervisor::new(), &r);
    let p = tc
        .problems
        .iter()
        .find(|p| p.kind == ProblemKind::DeclaredMismatch(ToolName::Elixir))
        .unwrap();
    assert!(
        p.message.contains(".tool-versions declares elixir 1.19"),
        "{}",
        p.message
    );
}

#[test]
fn explicit_paths() {
    let t = TempDir::new("tc-explicit");
    let otp = t.fake_otp("otp", "29.2", "17.1.3");
    let ex = t.fake_elixir("elixir", "1.20.5", None);
    let elixir_name = if cfg!(windows) {
        "elixir.bat"
    } else {
        "elixir"
    };
    let mut r = req(&t, None, Trust::Untrusted, &[&otp]);
    r.method = MethodConfig::Explicit(ExplicitPaths {
        elixir: Some(ex.join(elixir_name)),
        ..ExplicitPaths::default()
    });
    let tc = resolve(&Supervisor::new(), &r);
    assert_eq!(tc.elixir.as_ref().unwrap().method, Method::Explicit);
    assert!(tc.mix.is_some(), "mix is taken from next to elixir");
    assert_eq!(tc.erl.as_ref().unwrap().method, Method::Inherited);
    assert!(tc.window.is_inside());

    r.method = MethodConfig::Explicit(ExplicitPaths {
        elixir: Some(t.path().join("nope/elixir")),
        ..ExplicitPaths::default()
    });
    let tc = resolve(&Supervisor::new(), &r);
    let p = &tc.problems[0];
    assert_eq!(p.kind, ProblemKind::NotFound(ToolKind::Elixir));
    assert!(p.detail.contains("nope"), "{}", p.detail);
}

#[test]
fn split_install_is_a_warning() {
    let t = TempDir::new("tc-split");
    let otp = t.fake_otp("otp", "29.2", "17.1.3");
    let ex = t.fake_elixir("elixir", "1.20.5", None);
    let other = t.fake_elixir("other", "1.19.7", None);
    for tool in ["mix", "iex"] {
        let name = if cfg!(windows) {
            format!("{tool}.bat")
        } else {
            tool.to_owned()
        };
        std::fs::remove_file(ex.join(name)).unwrap();
    }
    let tc = resolve(
        &Supervisor::new(),
        &req(&t, None, Trust::Untrusted, &[&ex, &other, &otp]),
    );
    assert!(kinds(&tc).contains(&ProblemKind::SplitInstall(ToolKind::Mix)));
}

#[test]
fn unreadable_declarations_are_reported() {
    let t = TempDir::new("tc-bad");
    let proj = t.mkdir("proj");
    t.write("proj/mise.toml", "[tools\n");
    let empty = t.mkdir("empty");
    let tc = resolve(
        &Supervisor::new(),
        &req(&t, Some(&proj), Trust::Untrusted, &[&empty]),
    );
    assert!(kinds(&tc).contains(&ProblemKind::DeclarationUnreadable));
}

#[test]
fn version_matching() {
    assert!(version_matches("1.19", "1.19.7"));
    assert!(version_matches("1.19.7-otp-28", "1.19.7"));
    assert!(!version_matches("1.19", "1.20.5"));
    assert!(!version_matches("1.1", "1.19.7"));
    assert!(version_matches("28", "28.5.0.10"));
    assert!(version_matches("latest", "1.20.5"));
    assert!(version_matches("system", "1.20.5"));
}

#[test]
fn parses_version_output() {
    let out = "Erlang/OTP 27 [erts-15.0] [source] [64-bit] [smp:16:16]\n\nElixir 1.17.2 (compiled with Erlang/OTP 27)\n";
    assert_eq!(
        parse_version(out),
        Some(("1.17.2".into(), Some("27".into())))
    );
    assert_eq!(parse_version("garbage"), None);
    assert_eq!(find_on_path("elixir", OsStr::new("")), None);
}

/// EXP-07 (ADR 1081): an inherited `ERL_ROOTDIR` would make the resolved `erl` boot another
/// OTP, so toolchain children never inherit it; the toolchain's own variables still win, and
/// the user's other variables are inherited as in a terminal.
#[test]
fn children_never_inherit_erl_rootdir() {
    let t = TempDir::new("tc-rootdir");
    let otp = t.fake_otp("otp", "28.5.0.10", "16.4.0.9");
    let ex = t.fake_elixir("elixir", "1.19.7", None);
    let proj = t.mkdir("proj");
    let sup = Supervisor::new();
    let mut tc = resolve(&sup, &req(&t, Some(&proj), Trust::Untrusted, &[&ex, &otp]));
    let spec = tc.apply_env(CommandSpec::new("erl"));
    assert_eq!(spec.get_env("ERL_ROOTDIR"), Some(None));
    assert_eq!(spec.get_env("ERL_LIBS"), None, "inherited as in a terminal");
    assert!(spec.get_env("PATH").is_some_and(|v| v.is_some()));
    tc.env
        .push(("ERL_ROOTDIR".into(), "/from/the/manager".into()));
    let spec = tc.apply_env(CommandSpec::new("erl"));
    assert_eq!(
        spec.get_env("ERL_ROOTDIR"),
        Some(Some(std::ffi::OsStr::new("/from/the/manager")))
    );
}

/// EXP-06: a changed declaration that resolves to another Elixir is a different toolchain;
/// resolving the same one again is not; removing the resolved install is noticed.
#[test]
fn toolchain_changes_are_told_apart() {
    let t = TempDir::new("tc-change");
    let a = t.fake_elixir("mise/installs/elixir/1.19.7-otp-28", "1.19.7", None);
    let _b = t.fake_elixir("mise/installs/elixir/1.20.5-otp-29", "1.20.5", None);
    t.fake_otp("mise/installs/erlang/28.5.0.10", "28.5.0.10", "16.4.0.9");
    t.fake_otp("mise/installs/erlang/29.2", "29.2", "17.0.1");
    let proj = t.mkdir("proj");
    let sup = Supervisor::new();
    let at = |elixir: &str, erlang: &str| {
        t.write(
            "proj/mise.toml",
            &format!("[tools]\nelixir = \"{elixir}\"\nerlang = \"{erlang}\"\n"),
        );
        resolve(&sup, &req(&t, Some(&proj), Trust::Untrusted, &[]))
    };
    let old = at("1.19", "28");
    assert!(old.elixir.is_some(), "{:?}", old.problems);
    let again = at("1.19", "28");
    assert!(old.runs_same_as(&again));
    let new = at("1.20", "29");
    assert_eq!(new.versions.elixir.as_ref().unwrap().to_string(), "1.20.5");
    assert!(!old.runs_same_as(&new));
    assert!(!old.executables_gone());
    std::fs::remove_dir_all(&a).unwrap();
    assert!(old.executables_gone());
    assert!(!new.executables_gone());
}
