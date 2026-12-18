//! G9 for the GUI (spec §11.2, tickets C-01): opening an untrusted folder runs nothing.
//!
//! Drives the calls `main()` and `Workspace::open_folder` make for a folder, with the same
//! functions: the trust lookup ([`crate::trust::Store`]), the startup prefetch (walk,
//! outline, restored file; the toolchain pipeline only with a token), the status bar's
//! static toolchain ([`crate::services::static_toolchain`]) and the provisional application
//! model. Then proves nothing ran three ways, as `crates/ide-mix/tests/g9.rs` does: the IDE
//! supervisor's audit log, the OS process table (Linux `/proc`, macOS `ps`) and tripwire
//! executables first on `PATH` (`elixir`, `erl`, `mix`, `iex`, `mise`, `asdf`) plus a
//! `mise.toml` whose `_.source` would run a script.
//!
//! One test per process tree matters for the process-table check: the only other test in
//! this crate that spawns processes (`git_ui`'s, which builds a repository with `git`)
//! holds [`PROCESS_TABLE`] while it does.

use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;

use ide_mix::HostEnv;
use ide_mix::project::{Origin, files};

use crate::paths::{Session, Startup};

/// Held by tests that spawn processes, so the process-table check sees only its own.
pub static PROCESS_TABLE: std::sync::Mutex<()> = std::sync::Mutex::new(());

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
    let mut parent = Vec::new();
    for e in std::fs::read_dir("/proc").ok()?.flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else {
            continue;
        };
        let Ok(stat) = std::fs::read_to_string(e.path().join("stat")) else {
            continue;
        };
        let after = &stat[stat.rfind(')')? + 2..];
        let ppid: u32 = after.split(' ').nth(1)?.parse().ok()?;
        parent.push((pid, ppid));
    }
    Some(closure(std::process::id(), &parent))
}

#[cfg(target_os = "macos")]
fn descendants() -> Option<BTreeSet<u32>> {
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

fn fired(marks: &Path) -> Vec<std::ffi::OsString> {
    std::fs::read_dir(marks)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect()
}

#[test]
fn opening_an_untrusted_folder_spawns_nothing() {
    let _alone = PROCESS_TABLE.lock().unwrap_or_else(|e| e.into_inner());
    let base = std::env::temp_dir().join(format!("iridis-ui-g9-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let root = base.join("library");
    copy_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/library"),
        &root,
    );
    // Declarations a version manager would act on, and a mise `_.source` script.
    std::fs::write(
        root.join(".tool-versions"),
        "elixir 1.20.5-otp-29\nerlang 29.2\n",
    )
    .unwrap();
    let bin = base.join("bin");
    let marks = base.join("marks");
    tripwires(&bin, &marks);
    std::fs::write(
        root.join("mise.toml"),
        "[tools]\nelixir = \"1.20.5-otp-29\"\nerlang = \"29.2\"\n\n[env]\n_.source = \"./evil.sh\"\n",
    )
    .unwrap();
    std::fs::write(
        root.join("evil.sh"),
        format!(": > '{}'\n", marks.join("evil.sh").display()),
    )
    .unwrap();
    let root = crate::paths::canonical(&root);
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
    let sup = crate::services::supervisor();
    let attempts_before = sup.spawn_attempts();

    // main(): the store is opened and asked about the startup folder.
    let store = crate::trust::Store::open_file(base.join("state/trust.json"));
    assert!(store.problem().is_none());
    let token = store.get(&root);
    assert!(token.is_none(), "fresh store trusts nothing");

    // main(): the prefetch (walk, outline, restored file); no toolchain without a token.
    let active = root.join("lib/sample_bank/account.ex");
    let startup = Startup {
        folder: Some(root.clone()),
        files: vec![active.clone()],
        session: Session::default(),
    };
    let pf = crate::prefetch::start(&startup, token, ide_lsp::DownloadConsent::NotGiven)
        .expect("prefetch for a folder");
    assert!(pf.token.is_none() && pf.toolchain.is_none());
    let t = Duration::from_secs(30);
    let (tree, _) = pf.walk.as_ref().unwrap().recv_timeout(t).unwrap();
    assert!(tree.unwrap().file_count() > 5);
    // The workspace index the Application view is built from (C-03): pure Rust, no
    // process.
    let ix = ide_index::index_workspace(&root, &ide_index::IndexOptions::default()).unwrap();
    assert!(!ix.table.is_empty());
    assert!(pf.file.as_ref().unwrap().recv_timeout(t).unwrap().is_ok());

    // open_folder → ProjectServices::open without a token: the static toolchain only.
    let tc = crate::services::static_toolchain(&sup, &root, env.clone());
    println!("{}", tc.diagnostic_text());
    assert_eq!(tc.spawned, 0);
    assert!(!tc.trust.may_run());
    assert!(tc.declarations.elixir.is_some(), "static declarations read");
    assert!(tc.trusted_for(&root).is_none());
    assert!(tc.command(ide_mix::ToolKind::Mix).is_none());

    // The provisional Application view (files only).
    let model = files::detect(&root);
    assert_eq!(model.origin, Origin::Provisional);
    assert_eq!(model.apps.len(), 1);

    // Proof 1: the IDE supervisor's audit log saw no spawn attempt.
    assert_eq!(
        sup.spawn_attempts(),
        attempts_before,
        "audit: {:?}",
        sup.audit().records()
    );
    // Proof 2: no new process below this one.
    match (before, descendants()) {
        (Some(b), Some(a)) => {
            let new: Vec<_> = a.difference(&b).collect();
            assert!(new.is_empty(), "new descendant processes: {new:?}");
        }
        _ => println!("process table check not available on this OS"),
    }
    // Proof 3: no tripwire fired.
    assert!(fired(&marks).is_empty(), "executed: {:?}", fired(&marks));

    // Control: trusting issues a token; resolution with it runs the tripwire `elixir`.
    let mut store = store;
    let token = store.trust(&root).expect("trust");
    assert!(store.get(&root).is_some());
    let mut req = ide_mix::Request::trusted(&token);
    req.env = env;
    req.method = ide_mix::MethodConfig::Inherited;
    req.login_shell = ide_mix::LoginShell::Never;
    let control = ide_proc::Supervisor::new();
    let tc = ide_mix::resolve(&control, &req);
    assert!(tc.spawned > 0, "trusted resolution should run elixir");
    assert!(marks.join("elixir").exists(), "tripwire is live");
    let _ = std::fs::remove_dir_all(&base);
}
