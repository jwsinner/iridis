use super::*;
use crate::testutil::TempDir;

fn store(t: &TempDir) -> (PathBuf, TrustStore) {
    let f = t.path().join("state/trust.json");
    (f.clone(), TrustStore::open(f).unwrap())
}

#[test]
fn trust_get_revoke_persist() {
    let t = TempDir::new("trust-basic");
    let proj = t.mkdir("proj");
    let (file, mut s) = store(&t);
    assert!(!file.exists(), "opening creates nothing");
    assert!(!s.is_trusted(&proj));

    let tok = s.trust(&proj, None).unwrap();
    assert_eq!(tok.root(), proj);
    assert!(tok.is_valid() && tok.covers(&proj));
    assert!(s.is_trusted(&proj));
    assert_eq!(s.get(&proj).unwrap(), tok, "same grant handed out again");
    // Idempotent.
    assert_eq!(s.trust(&proj, None).unwrap(), tok);
    assert_eq!(s.records().count(), 1);

    // Persisted, and a fresh store sees it.
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("\"schema\": 1"), "{text}");
    let s2 = TrustStore::open(&file).unwrap();
    assert!(s2.is_trusted(&proj));
    let rec = s2.record_for(&proj).unwrap();
    assert!(rec.trusted_at <= SystemTime::now());
    assert!(rec.toolchain.is_none());

    let rev = s.revoke(&proj).unwrap().unwrap();
    assert_eq!(rev.root, proj);
    assert!(!tok.is_valid(), "revocation reaches outstanding tokens");
    assert!(!tok.covers(&proj));
    assert!(tok.check().is_err());
    assert!(!s.is_trusted(&proj));
    assert!(s.revoke(&proj).unwrap().is_none());
    assert!(!TrustStore::open(&file).unwrap().is_trusted(&proj));

    // Trusting again issues a new grant; the old token stays dead.
    let tok2 = s.trust(&proj, None).unwrap();
    assert_ne!(tok2, tok);
    assert!(tok2.is_valid() && !tok.is_valid());

    // No temp files left behind.
    let names: Vec<_> = std::fs::read_dir(file.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, vec![std::ffi::OsString::from("trust.json")]);
}

#[test]
fn nested_roots_inherit_downward_only() {
    let t = TempDir::new("trust-nested");
    let outer = t.mkdir("umbrella");
    let child = t.mkdir("umbrella/apps/ledger");
    let sibling = t.mkdir("umbrella-other");
    let mut s = TrustStore::in_memory();
    let o = s.trust(&outer, None).unwrap();
    assert_eq!(
        s.get(&child).unwrap(),
        o,
        "child inherits the umbrella's trust"
    );
    assert!(o.covers(&child));
    assert!(
        !s.is_trusted(&sibling),
        "prefix of the name is not a parent"
    );
    assert!(!s.is_trusted(t.path()), "never upward");

    // An explicitly trusted child is its own grant and wins (innermost).
    let c = s.trust(&child, None).unwrap();
    assert_eq!(s.get(&child).unwrap(), c);
    // Revoking via the child path removes the child's own record only.
    let r = s.revoke(&child).unwrap().unwrap();
    assert_eq!(r.root, child);
    assert_eq!(s.get(&child).unwrap(), o, "still inherited");
    // Revoking via the child path now revokes the umbrella that covers it.
    let r = s.revoke(&child).unwrap().unwrap();
    assert_eq!(r.root, outer);
    assert!(!o.is_valid());
}

#[cfg(unix)]
#[test]
fn symlinks_resolve_to_the_target() {
    let t = TempDir::new("trust-link");
    let real = t.mkdir("real");
    let other = t.mkdir("other");
    let link = t.path().join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let mut s = TrustStore::in_memory();
    let tok = s.trust(&link, None).unwrap();
    assert_eq!(tok.root(), real, "the canonical target is stored");
    assert!(s.is_trusted(&real));
    assert!(s.is_trusted(&link));
    assert!(s.is_trusted(&t.path().join("real/../real")));
    // Re-pointing the link does not carry trust to the new target.
    std::fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(&other, &link).unwrap();
    assert!(!s.is_trusted(&link));
}

/// VSC-24, JB-32: trust is decided on the real path, so links can't carry it out of a
/// trusted folder or into an untrusted one. A link inside a trusted folder pointing outside
/// it is untrusted; a link elsewhere to a trusted folder is trusted; revoking through a link
/// revokes the target, for every path that reaches it; a token never covers a path that a
/// link inside the trusted folder leads out of. Main trusted a path that did not exist yet
/// below such a link (`trusted/vendor/sub`): it fell back to the path as written.
#[cfg(unix)]
#[test]
fn links_never_carry_trust_across_folders() {
    use std::os::unix::fs::symlink;
    let t = TempDir::new("trust-links-out");
    let trusted = t.mkdir("trusted");
    let evil = t.mkdir("evil");
    symlink(&evil, trusted.join("vendor")).unwrap();
    symlink(&trusted, t.path().join("alias")).unwrap();
    let mut s = TrustStore::in_memory();
    let tok = s.trust(&trusted, None).unwrap();
    // Out through a link: untrusted, and not covered by the token.
    assert!(!s.is_trusted(&trusted.join("vendor")));
    assert!(!s.is_trusted(&trusted.join("vendor/sub")));
    assert!(s.get(&trusted.join("vendor")).is_none());
    assert!(!tok.covers(&trusted.join("vendor")));
    // Into the trusted folder through a link: trusted.
    assert!(s.is_trusted(&t.path().join("alias")));
    // `..` out of the trusted folder: untrusted, through a missing folder too.
    assert!(!s.is_trusted(&trusted.join("../evil")));
    assert!(!s.is_trusted(&trusted.join("missing/../../evil/x")));
    assert!(s.is_trusted(&trusted.join("missing/new")));
    // Revoking through the alias revokes the folder itself.
    assert!(s.revoke(&t.path().join("alias")).unwrap().is_some());
    assert!(!s.is_trusted(&trusted));
    assert!(!s.is_trusted(&t.path().join("alias")));
}

#[test]
fn rejects_files_and_missing_paths() {
    let t = TempDir::new("trust-bad");
    let f = t.write("file.txt", "x");
    let mut s = TrustStore::in_memory();
    assert!(matches!(
        s.trust(&f, None),
        Err(TrustError::NotADirectory(_))
    ));
    assert!(matches!(
        s.trust(&t.path().join("missing"), None),
        Err(TrustError::Io(_))
    ));
    assert_eq!(s.records().count(), 0);
}

#[test]
fn toolchain_choice_round_trips() {
    let t = TempDir::new("trust-tc");
    let proj = t.mkdir("p");
    let (file, mut s) = store(&t);
    let explicit = MethodConfig::Explicit(ExplicitPaths {
        elixir: Some(PathBuf::from("/opt/elixir/bin/elixir")),
        erl: None,
        mix: None,
    });
    let tok = s.trust(&proj, Some(MethodConfig::Mise)).unwrap();
    assert_eq!(
        TrustStore::open(&file)
            .unwrap()
            .record_for(&proj)
            .unwrap()
            .toolchain,
        Some(MethodConfig::Mise)
    );
    s.set_toolchain(&tok, Some(explicit.clone())).unwrap();
    let s2 = TrustStore::open(&file).unwrap();
    assert_eq!(s2.record_for(&proj).unwrap().toolchain, Some(explicit));
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("\"method\": \"explicit\""), "{text}");
}

#[test]
fn second_process_changes_are_merged() {
    let t = TempDir::new("trust-merge");
    let a = t.mkdir("a");
    let b = t.mkdir("b");
    let (file, mut s1) = store(&t);
    let mut s2 = TrustStore::open(&file).unwrap();
    let ta = s1.trust(&a, None).unwrap();
    // s2 has not reloaded but its write must not drop `a`.
    s2.trust(&b, None).unwrap();
    let s3 = TrustStore::open(&file).unwrap();
    assert!(s3.is_trusted(&a) && s3.is_trusted(&b));
    // s1 picks up `b` on reload; `a`'s token stays valid.
    assert!(s1.reload().unwrap().is_empty());
    assert!(s1.is_trusted(&b));
    assert!(ta.is_valid());
    // s2 revokes `a`; s1 learns of it on reload and its token dies.
    s2.reload().unwrap();
    s2.revoke(&a).unwrap().unwrap();
    let revs = s1.reload().unwrap();
    assert_eq!(revs.len(), 1);
    assert_eq!(revs[0].root, a);
    assert!(!ta.is_valid());
    assert!(!s1.is_trusted(&a));
}

#[test]
fn corrupt_and_newer_files_are_never_overwritten() {
    let t = TempDir::new("trust-corrupt");
    let proj = t.mkdir("p");
    let file = t.write("trust.json", "{ not json");
    assert!(matches!(
        TrustStore::open(&file),
        Err(TrustError::Corrupt { .. })
    ));
    let mut s = TrustStore::recover(&file).unwrap();
    assert!(t.path().join("trust.json.corrupt").exists());
    s.trust(&proj, None).unwrap();
    assert!(TrustStore::open(&file).unwrap().is_trusted(&proj));

    let newer = t.write(
        "newer.json",
        r#"{"schema": 2, "roots": [], "future": true}"#,
    );
    assert!(matches!(
        TrustStore::open(&newer),
        Err(TrustError::NewerSchema { schema: 2, .. })
    ));
    // A store opened before the newer version wrote refuses to overwrite it.
    let shared = t.path().join("shared.json");
    let mut old = TrustStore::open(&shared).unwrap();
    std::fs::write(&shared, r#"{"schema": 9}"#).unwrap();
    assert!(matches!(
        old.trust(&proj, None),
        Err(TrustError::NewerSchema { .. })
    ));
    assert_eq!(
        std::fs::read_to_string(&shared).unwrap(),
        r#"{"schema": 9}"#
    );
}

#[cfg(unix)]
#[test]
fn revoke_lists_and_blocks_project_runs() {
    use ide_proc::{CommandSpec, StopOptions};
    let t = TempDir::new("trust-revoke");
    let proj = t.mkdir("p");
    let mut s = TrustStore::in_memory();
    let tok = s.trust(&proj, None).unwrap();
    let sup = Supervisor::new();
    let sleep = || CommandSpec::new("/bin/sh").args(["-c", "sleep 30"]);
    // Through the token (cwd anywhere) and directly (cwd inside the project).
    let mut a = tok.spawn(&sup, &sleep()).unwrap();
    let mut b = sup.spawn(&sleep().cwd(proj.join("."))).unwrap();
    // Unrelated: neither through the token nor in the project.
    let mut c = sup.spawn(&sleep().cwd(t.path())).unwrap();

    let preview = s.preview_revoke(&proj).unwrap();
    assert!(tok.is_valid(), "preview revokes nothing");
    let rev = s.revoke(&proj).unwrap().unwrap();
    assert_eq!(rev, preview);
    assert_eq!(rev.runs, vec![a.run_id()]);
    let stop = rev.to_stop(&sup.audit());
    assert_eq!(stop, {
        let mut v = vec![a.run_id(), b.run_id()];
        v.sort();
        v
    });
    for p in [&mut a, &mut b] {
        assert!(stop.contains(&p.run_id()));
        let r = p.stop(StopOptions::with_grace(Duration::ZERO)).unwrap();
        assert!(r.remaining.is_empty());
    }
    assert!(c.try_wait().unwrap().is_none(), "unrelated run untouched");
    c.stop(StopOptions::with_grace(Duration::ZERO)).unwrap();

    let before = sup.spawn_attempts();
    let e = tok.spawn(&sup, &sleep()).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(
        sup.spawn_attempts(),
        before,
        "a revoked token attempts nothing"
    );
}

#[test]
fn windows_paths_simplify_losslessly() {
    let cases = [
        (r"\\?\C:\Users\me\proj", r"C:\Users\me\proj"),
        (r"\\?\c:\x", r"C:\x"),
        (r"d:\x", r"D:\x"),
        (r"\\?\UNC\server\share\proj", r"\\server\share\proj"),
        (r"\\server\share\proj", r"\\server\share\proj"),
        // Not representable without the verbatim prefix: kept as is.
        (r"\\?\C:\proj\trailing.", r"\\?\C:\proj\trailing."),
        (r"\\?\C:\proj\space ", r"\\?\C:\proj\space "),
        (r"\\?\C:\proj\con", r"\\?\C:\proj\con"),
        (r"\\?\C:\proj\NUL.txt", r"\\?\C:\proj\NUL.txt"),
        (
            r"\\?\Volume{0a0b0c0d-0000-0000-0000-000000000000}\x",
            r"\\?\Volume{0a0b0c0d-0000-0000-0000-000000000000}\x",
        ),
        ("/home/me/proj", "/home/me/proj"),
    ];
    for (input, want) in cases {
        assert_eq!(simplify_windows(input), want, "{input}");
    }
    let long = format!(r"\\?\C:\{}", "a".repeat(300));
    assert_eq!(simplify_windows(&long), long);
}

#[cfg(windows)]
#[test]
fn windows_roots_are_plain_and_case_stable() {
    let t = TempDir::new("trust-win");
    let proj = t.mkdir("Proj");
    let mut s = TrustStore::in_memory();
    let tok = s.trust(&proj, None).unwrap();
    let root = tok.root().to_str().unwrap().to_owned();
    assert!(!root.starts_with(r"\\?\"), "{root}");
    // A differently cased spelling canonicalizes to the on-disk case.
    let lower = PathBuf::from(proj.to_str().unwrap().to_lowercase());
    assert!(s.is_trusted(&lower), "{}", lower.display());
}
