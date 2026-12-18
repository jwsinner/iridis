//! G9 (spec §11.2, ticket C-01): opening an untrusted project runs nothing.
//!
//! "Opening" is everything the IDE does for a project before the user trusts it: look the
//! root up in the trust store, resolve the toolchain from static declarations, build the
//! provisional application model, evaluate re-probe triggers. The test proves nothing ran
//! three independent ways:
//!
//! 1. `ide-proc`'s audit log: zero spawn attempts (every IDE spawn goes through it).
//! 2. The OS process table: no new process below this test process (Linux `/proc`, macOS
//!    `ps`; skipped on Windows, where 1 and 3 still run).
//! 3. Tripwires: fake `elixir`, `erl`, `mix`, `iex`, `mise` and `asdf` first on `PATH`,
//!    each writing a marker file if anything executes it, and a project declaring versions
//!    in `.tool-versions` and `mise.toml` (which a version manager would act on).
//!
//! This file holds exactly one test so no other test's processes share the process tree.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use ide_mix::project::{Origin, files, reprobe};
use ide_mix::toolchain::{LoginShell, MethodConfig, Request, resolve};
use ide_mix::{HostEnv, ToolKind, TrustStore};
use ide_proc::Supervisor;

fn copy_dir(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    for e in std::fs::read_dir(src).unwrap() {
        let e = e.unwrap();
        let (p, q) = (e.path(), dst.join(e.file_name()));
        if e.file_type().unwrap().is_dir() {
            copy_dir(&p, &q);
        } else {
            std::fs::copy(&p, &q).unwrap();
        }
    }
}

/// PIDs of every live descendant of this process.
#[cfg(target_os = "linux")]
fn descendants() -> Option<BTreeSet<u32>> {
    let me = std::process::id();
    let mut parent = Vec::new();
    for e in std::fs::read_dir("/proc").ok()?.flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else {
            continue;
        };
        let Ok(stat) = std::fs::read_to_string(e.path().join("stat")) else {
            continue; // exited meanwhile
        };
        // pid (comm) state ppid ...; comm may contain spaces and parentheses.
        let after = &stat[stat.rfind(')')? + 2..];
        let ppid: u32 = after.split(' ').nth(1)?.parse().ok()?;
        parent.push((pid, ppid));
    }
    Some(closure(me, &parent))
}

#[cfg(target_os = "macos")]
fn descendants() -> Option<BTreeSet<u32>> {
    // `ps` is itself a child of this process: excluded by its PID.
    let child = std::process::Command::new("ps")
        .args(["-A", "-o", "pid=,ppid="])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .ok()?;
    let ps = child.id();
    let out = child.wait_with_output().ok()?;
    let parent: Vec<(u32, u32)> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace().map(|x| x.parse::<u32>().ok());
            Some((it.next()??, it.next()??))
        })
        .filter(|(pid, _)| *pid != ps)
        .collect();
    Some(closure(std::process::id(), &parent))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn descendants() -> Option<BTreeSet<u32>> {
    None
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn closure(root: u32, parent: &[(u32, u32)]) -> BTreeSet<u32> {
    let mut out = BTreeSet::new();
    let mut frontier = vec![root];
    while let Some(p) = frontier.pop() {
        for (c, pp) in parent {
            if *pp == p && out.insert(*c) {
                frontier.push(*c);
            }
        }
    }
    out
}

/// Fake toolchain executables that leave a marker in `marks` when run.
fn tripwires(bin: &Path, marks: &Path) {
    std::fs::create_dir_all(bin).unwrap();
    std::fs::create_dir_all(marks).unwrap();
    for name in ["elixir", "erl", "mix", "iex", "elixirc", "mise", "asdf"] {
        let mark = marks.join(name);
        if cfg!(windows) {
            std::fs::write(
                bin.join(format!("{name}.bat")),
                format!("@echo ran > \"{}\"\r\n", mark.display()),
            )
            .unwrap();
        } else {
            let p = bin.join(name);
            std::fs::write(&p, format!("#!/bin/sh\n: > '{}'\n", mark.display())).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
    }
}

#[test]
fn opening_an_untrusted_project_runs_nothing() {
    let base =
        PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("g9-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let root = base.join("umbrella");
    copy_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/umbrella"),
        &root,
    );
    std::fs::write(
        root.join(".tool-versions"),
        "elixir 1.20.5-otp-29\nerlang 29.2\n",
    )
    .unwrap();
    std::fs::write(
        root.join("mise.toml"),
        "[tools]\nelixir = \"1.20.5-otp-29\"\nerlang = \"29.2\"\n\n[env]\n_.source = \"./evil.sh\"\n",
    )
    .unwrap();
    let bin = base.join("bin");
    let marks = base.join("marks");
    tripwires(&bin, &marks);
    // What mise's `_.source` would run.
    std::fs::write(
        root.join("evil.sh"),
        format!(": > '{}'\n", marks.join("evil.sh").display()),
    )
    .unwrap();
    let mut env = HostEnv::from_vars([
        ("PATH", bin.clone().into_os_string()),
        ("HOME", base.join("home").into_os_string()),
        ("MISE_DATA_DIR", base.join("mise").into_os_string()),
        ("ASDF_DATA_DIR", base.join("asdf").into_os_string()),
        ("XDG_CONFIG_HOME", base.join("config").into_os_string()),
    ]);
    if cfg!(windows) {
        env.set("PATHEXT", ".COM;.EXE;.BAT;.CMD");
    }

    let before = descendants();
    let sup = Supervisor::new();

    // 1. Trust store: the root is not trusted.
    let store = TrustStore::open(base.join("state/trust.json")).unwrap();
    assert!(store.get(&root).is_none());

    // 2. Toolchain: static declarations only, with the default policies (login shell
    //    only if trusted, version manager only if trusted).
    //    Once with the default method (mise is declared, so mise), once with the
    //    inherited PATH, where the tripwire `elixir` is found and would be probed.
    let mut req = Request::untrusted(&root);
    req.env = env.clone();
    let mut inherited = req.clone();
    inherited.method = MethodConfig::Inherited;
    for req in [&req, &inherited] {
        let tc = resolve(&sup, req);
        println!("{}", tc.diagnostic_text());
        assert!(!tc.trust.may_run());
        assert_eq!(tc.spawned, 0);
        assert!(
            tc.declarations.elixir.is_some() && tc.declarations.erlang.is_some(),
            "static declarations read"
        );
        for kind in [
            ToolKind::Elixir,
            ToolKind::Mix,
            ToolKind::Iex,
            ToolKind::Erl,
        ] {
            assert!(
                tc.command(kind).is_none(),
                "untrusted toolchain hands out {kind:?}"
            );
        }
        assert!(tc.trusted_for(&root).is_none());
    }

    // 3. Provisional application model, from files.
    let model = files::detect(&root);
    assert_eq!(model.origin, Origin::Provisional);
    let names: Vec<&str> = model.apps.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["ledger", "notify"]);

    // 4. Re-probe triggers are evaluated without running anything.
    assert!(reprobe::trigger(&model, &root.join("mix.exs")).is_some());

    // The project probe and Expert need a `TrustedProject`, which only `store.trust`
    // issues: there is no call to make here (enforced by the type system).

    // Proof 1: the audit log.
    assert_eq!(
        sup.spawn_attempts(),
        0,
        "audit: {:?}",
        sup.audit().records()
    );
    assert!(sup.audit().records().is_empty());

    // Proof 2: the OS process table.
    match (before, descendants()) {
        (Some(b), Some(a)) => {
            let new: Vec<_> = a.difference(&b).collect();
            assert!(new.is_empty(), "new descendant processes: {new:?}");
            println!("process table: {} descendants before and after", b.len());
        }
        _ => println!("process table check not available on this OS"),
    }

    // Proof 3: no tripwire fired.
    let fired: Vec<_> = std::fs::read_dir(&marks)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert!(fired.is_empty(), "executed: {fired:?}");

    // Control: the tripwires are live. Once trusted, the same resolution runs `elixir`.
    let mut store = store;
    let token = store.trust(&root, None).unwrap();
    let mut trusted = Request::trusted(&token);
    trusted.env = env;
    trusted.method = MethodConfig::Inherited;
    trusted.login_shell = LoginShell::Never;
    let tc = resolve(&sup, &trusted);
    assert!(tc.spawned > 0 && sup.spawn_attempts() > 0);
    assert!(
        marks.join("elixir").exists(),
        "tripwire did not fire when trusted"
    );
    let _ = std::fs::remove_dir_all(&base);
}
