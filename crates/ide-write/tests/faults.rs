//! What each fault does to the file (docs/testing/file-safety.md): a write that cannot
//! finish leaves the original byte for byte; a refused rename falls back to an in-place
//! rewrite from a full copy; links, modes, groups and extended attributes survive.

use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;

use ide_write::fault::{self, Fault};
use ide_write::{How, InPlace, Options};

const OPTS: Options = Options::new("iridis-test");

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let p = std::env::temp_dir().join(format!("ide-write-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        Dir(p)
    }
    fn join(&self, n: &str) -> PathBuf {
        self.0.join(n)
    }
    fn names(&self) -> Vec<String> {
        let mut v: Vec<_> = fs::read_dir(&self.0)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(unix)]
fn in_child(name: &str, body: impl FnOnce()) {
    const VAR: &str = "IDE_WRITE_FAULTS_CHILD";
    if std::env::var(VAR).as_deref() == Ok(name) {
        body();
        return;
    }
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([name, "--exact", "--nocapture", "--test-threads=1"])
        .env(VAR, name)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && stdout.contains("1 passed"),
        "child failed:\n{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Proves: with the disk "full" (RLIMIT_FSIZE, unprivileged), the original survives byte
/// for byte and no temporary file is left.
#[cfg(unix)]
#[test]
fn a_file_size_limit_leaves_the_original() {
    in_child("a_file_size_limit_leaves_the_original", || {
        let d = Dir::new("rlimit");
        let p = d.join("big.ex");
        let original = vec![b'o'; 88_000];
        fs::write(&p, &original).unwrap();
        // SAFETY: plain libc calls in a single-threaded child.
        unsafe {
            libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
            let lim = libc::rlimit {
                rlim_cur: 32_768,
                rlim_max: libc::RLIM_INFINITY,
            };
            assert_eq!(libc::setrlimit(libc::RLIMIT_FSIZE, &lim), 0);
        }
        let e = ide_write::write(&p, &vec![b'n'; 90_000], &OPTS).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::FileTooLarge);
        assert_eq!(fs::read(&p).unwrap(), original);
        assert_eq!(d.names(), ["big.ex"]);
    });
}

/// Proves: a full disk or quota part-way through the temporary file leaves the original
/// (every platform, through the fault hook).
#[test]
fn a_full_disk_leaves_the_original() {
    let d = Dir::new("full");
    let p = d.join("a.ex");
    fs::write(&p, "original\n").unwrap();
    for kind in [io::ErrorKind::StorageFull, io::ErrorKind::QuotaExceeded] {
        fault::inject(&p, Fault::WriteFailsAfter(4, kind));
        let e = ide_write::write(&p, b"a much longer new text\n", &OPTS).unwrap_err();
        fault::clear(&p);
        assert_eq!(e.kind(), kind);
        assert!(!ide_write::describe(&e).is_empty());
        assert_eq!(fs::read_to_string(&p).unwrap(), "original\n");
        assert_eq!(d.names(), ["a.ex"]);
    }
}

/// Proves: when the rename is refused (Windows sharing violation, simulated), the file is
/// rewritten in place, keeping its identity, and shorter text leaves no old tail.
#[test]
fn a_refused_rename_rewrites_in_place_from_a_full_copy() {
    let d = Dir::new("refused");
    let p = d.join("a.ex");
    fs::write(&p, "a long original text\n").unwrap();
    #[cfg(unix)]
    let ino = std::os::unix::fs::MetadataExt::ino(&fs::metadata(&p).unwrap());
    fault::inject(&p, Fault::RenameRefused);
    let w = ide_write::write(&p, b"short\n", &OPTS).unwrap();
    fault::clear(&p);
    assert_eq!(w.how, How::InPlace(InPlace::RenameRefused));
    assert_eq!(fs::read_to_string(&p).unwrap(), "short\n");
    assert_eq!(w.len, 6);
    #[cfg(unix)]
    assert_eq!(
        std::os::unix::fs::MetadataExt::ino(&fs::metadata(&p).unwrap()),
        ino
    );
    assert_eq!(d.names(), ["a.ex"]);
}

/// Proves: a refused rename and then a failing in-place write keep the full new text in the
/// temporary file and say where, instead of losing it.
#[test]
fn an_in_place_write_that_fails_keeps_the_full_copy() {
    let d = Dir::new("inplace-fail");
    let p = d.join("a.ex");
    fs::write(&p, "original text\n").unwrap();
    fault::inject(&p, Fault::RenameRefused);
    fault::inject(&p, Fault::InPlaceFailsAfter(3, io::ErrorKind::Other));
    let e = ide_write::write(&p, b"the new text\n", &OPTS).unwrap_err();
    fault::clear(&p);
    assert!(e.to_string().contains("kept in"), "{e}");
    let kept: Vec<_> = d.names().into_iter().filter(|n| n != "a.ex").collect();
    assert_eq!(kept.len(), 1);
    assert_eq!(
        fs::read_to_string(d.join(&kept[0])).unwrap(),
        "the new text\n"
    );
}

/// Proves: just before the rename, the temporary file is complete and the target still
/// holds the old text (readers never see a partial file).
#[test]
fn the_target_is_old_until_the_rename() {
    let d = Dir::new("window");
    let p = d.join("a.ex");
    fs::write(&p, "old\n").unwrap();
    let (pp, dd) = (p.clone(), d.0.clone());
    fault::inject(
        &p,
        Fault::BeforeRename(Arc::new(move || {
            assert_eq!(fs::read_to_string(&pp).unwrap(), "old\n");
            let tmp: Vec<_> = fs::read_dir(&dd)
                .unwrap()
                .map(|e| e.unwrap().path())
                .filter(|q| *q != pp)
                .collect();
            assert_eq!(tmp.len(), 1);
            assert_eq!(fs::read_to_string(&tmp[0]).unwrap(), "new\n");
        })),
    );
    let w = ide_write::write(&p, b"new\n", &OPTS).unwrap();
    fault::clear(&p);
    assert_eq!(w.how, How::Renamed);
    assert_eq!(fs::read_to_string(&p).unwrap(), "new\n");
}

/// Proves (ADR 1400): a write names the identity of the file it made, the one at the path
/// afterwards, and a replaced file is not reported as moved.
#[test]
fn a_write_names_the_file_it_made() {
    let d = Dir::new("identity");
    let p = d.join("a.ex");
    fs::write(&p, "old\n").unwrap();
    let before = ide_write::entry(&p).unwrap().unwrap();
    let w = ide_write::write(&p, b"new\n", &OPTS).unwrap();
    let after = ide_write::entry(&p).unwrap().unwrap();
    assert!(after.is_file);
    assert_eq!(after.links, 1);
    assert!(w.id.is_some());
    assert_eq!(w.id, after.id);
    if cfg!(any(unix, windows)) {
        assert_ne!(before.id, after.id, "a rename makes a new file");
    }
    assert_eq!(w.moved_to, None, "replaced, not moved");
    assert_eq!(ide_write::entry(&d.join("none.ex")).unwrap(), None);
}

/// Proves (ADR 1402): another program moves the file inside the write (after it began,
/// before its rename), so the rename makes a new file at the old name; the write says where
/// the original went. Linux and macOS (a handle on the original); elsewhere `None`.
#[test]
fn a_move_inside_the_write_is_reported() {
    let d = Dir::new("moved");
    let a = d.join("a.ex");
    let b = d.join("b.ex");
    fs::write(&a, "old\n").unwrap();
    let (aa, bb) = (a.clone(), b.clone());
    fault::inject(
        &a,
        Fault::BeforeRename(Arc::new(move || fs::rename(&aa, &bb).unwrap())),
    );
    let w = ide_write::write(&a, b"new\n", &OPTS).unwrap();
    fault::clear(&a);
    assert_eq!(fs::read_to_string(&a).unwrap(), "new\n");
    assert_eq!(fs::read_to_string(&b).unwrap(), "old\n");
    if cfg!(any(target_os = "linux", target_os = "macos")) {
        let got = w.moved_to.expect("the move was not seen");
        assert_eq!(
            fs::canonicalize(got).unwrap(),
            fs::canonicalize(&b).unwrap()
        );
    } else {
        assert_eq!(w.moved_to, None);
    }
}

/// Proves: concurrent writers of one path never share a temporary file; the file ends with
/// one complete version and nothing is left behind.
#[test]
fn concurrent_writes_never_mix() {
    let d = Dir::new("concurrent");
    let p = d.join("a.ex");
    fs::write(&p, "x").unwrap();
    let texts: Vec<Vec<u8>> = (0..8)
        .map(|i| vec![b'a' + i; 50_000 + i as usize])
        .collect();
    for _ in 0..25 {
        std::thread::scope(|s| {
            for t in &texts {
                let p = &p;
                s.spawn(move || ide_write::write(p, t, &OPTS).unwrap());
            }
        });
        let got = fs::read(&p).unwrap();
        assert!(texts.contains(&got), "a mixed file of {} bytes", got.len());
        assert_eq!(d.names(), ["a.ex"]);
    }
}

#[cfg(unix)]
#[test]
fn symlinks_are_followed_and_kept() {
    use std::os::unix::fs::symlink;
    let d = Dir::new("links");
    fs::create_dir_all(d.join("stow")).unwrap();
    let real = d.join("stow/settings.txt");
    fs::write(&real, "old").unwrap();
    symlink(&real, d.join("abs")).unwrap();
    symlink("abs", d.join("rel")).unwrap();
    for name in ["abs", "rel"] {
        let w = ide_write::write(&d.join(name), name.as_bytes(), &OPTS).unwrap();
        assert_eq!(w.path, real);
        assert!(
            fs::symlink_metadata(d.join(name))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read_to_string(&real).unwrap(), name);
    }
    // Dangling: the target is created; the link stays.
    symlink(d.join("stow/new.txt"), d.join("dangling")).unwrap();
    ide_write::write(&d.join("dangling"), b"made", &OPTS).unwrap();
    assert!(
        fs::symlink_metadata(d.join("dangling"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(fs::read_to_string(d.join("stow/new.txt")).unwrap(), "made");
    // A loop is an error, and nothing is created.
    symlink(d.join("loop2"), d.join("loop1")).unwrap();
    symlink(d.join("loop1"), d.join("loop2")).unwrap();
    assert!(ide_write::write(&d.join("loop1"), b"x", &OPTS).is_err());
    assert_eq!(fs::read_dir(d.join("stow")).unwrap().count(), 2);
}

/// Also on Windows (hardening Q, finding 7): there the link count comes from the file's
/// handle (`GetFileInformationByHandle`). On main the Windows writer always renamed, so `b`
/// kept the old text.
#[test]
fn hard_links_stay_one_file() {
    let d = Dir::new("hard");
    let a = d.join("a");
    fs::write(&a, "a long original text").unwrap();
    fs::hard_link(&a, d.join("b")).unwrap();
    let w = ide_write::write(&a, b"short", &OPTS).unwrap();
    assert_eq!(w.how, How::InPlace(InPlace::HardLinks));
    assert_eq!(fs::read_to_string(d.join("b")).unwrap(), "short");
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        assert_eq!(fs::metadata(&a).unwrap().nlink(), 2);
    }
    assert_eq!(d.names(), ["a", "b"]);
    // If the in-place write fails, the full copy replaces the file (links split, text safe).
    fault::inject(&a, Fault::InPlaceFailsAfter(2, io::ErrorKind::Other));
    let w = ide_write::write(&a, b"rescued", &OPTS).unwrap();
    fault::clear(&a);
    assert_eq!(w.how, How::Renamed);
    assert_eq!(fs::read_to_string(&a).unwrap(), "rescued");
    assert_eq!(d.names(), ["a", "b"]);
}

#[cfg(unix)]
#[test]
fn read_only_files_are_refused_until_made_writable() {
    use std::os::unix::fs::PermissionsExt as _;
    let d = Dir::new("ro");
    let p = d.join("a.ex");
    fs::write(&p, "ro").unwrap();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o444)).unwrap();
    let e = ide_write::write(&p, b"new", &OPTS).unwrap_err();
    if !ide_write::is_read_only_file(&e) {
        return; // root: nothing is read-only
    }
    assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(ide_write::describe(&e), "the file is read-only");
    assert_eq!(fs::read_to_string(&p).unwrap(), "ro");
    assert_eq!(d.names(), ["a.ex"]);
    ide_write::make_writable(&p).unwrap();
    ide_write::write(&p, b"new", &OPTS).unwrap();
    assert_eq!(fs::read_to_string(&p).unwrap(), "new");
    assert_eq!(
        fs::metadata(&p).unwrap().permissions().mode() & 0o777,
        0o644
    );
}

#[cfg(unix)]
#[test]
fn a_read_only_folder_fails_without_touching_the_file() {
    use std::os::unix::fs::PermissionsExt as _;
    let d = Dir::new("rodir");
    let sub = d.join("locked");
    fs::create_dir_all(&sub).unwrap();
    let p = sub.join("a.ex");
    fs::write(&p, "original").unwrap();
    fs::set_permissions(&sub, fs::Permissions::from_mode(0o555)).unwrap();
    let r = ide_write::write(&p, b"new", &OPTS);
    fs::set_permissions(&sub, fs::Permissions::from_mode(0o755)).unwrap();
    if r.is_ok() {
        return; // root
    }
    let e = r.unwrap_err();
    assert!(e.to_string().contains("not touched"), "{e}");
    assert_eq!(fs::read_to_string(&p).unwrap(), "original");
}

#[cfg(unix)]
#[test]
fn modes_groups_and_new_files() {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
    let d = Dir::new("modes");
    let p = d.join("run.sh");
    fs::write(&p, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o4750)).unwrap();
    // A second group we belong to, if any: the file is given it, and the save keeps it.
    // SAFETY: getgroups with a valid buffer.
    let groups = unsafe {
        let mut g = [0 as libc::gid_t; 64];
        let n = libc::getgroups(64, g.as_mut_ptr());
        g[..n.max(0) as usize].to_vec()
    };
    let mine = fs::metadata(&p).unwrap().gid();
    let other = groups.iter().copied().find(|g| *g != mine);
    if let Some(g) = other {
        std::os::unix::fs::chown(&p, None, Some(g)).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o750)).unwrap();
    }
    let before = fs::metadata(&p).unwrap();
    let w = ide_write::write(&p, b"#!/bin/sh\necho\n", &OPTS).unwrap();
    assert_eq!(w.how, How::Renamed);
    let after = fs::metadata(&p).unwrap();
    assert_eq!(after.mode() & 0o7777, before.mode() & 0o7777);
    assert_eq!(after.gid(), before.gid());
    assert_eq!(after.uid(), before.uid());
    eprintln!("group checked: {}", other.is_some());
    // A new file: executable when asked.
    let n = d.join("new.sh");
    ide_write::write(&n, b"x", &Options::new("t").executable(true)).unwrap();
    assert_eq!(fs::metadata(&n).unwrap().mode() & 0o777, 0o755);
    // Not a regular file.
    assert!(ide_write::write(&d.0, b"x", &OPTS).is_err());
}

#[cfg(target_os = "linux")]
fn xattr(p: &std::path::Path, name: &std::ffi::CStr, value: Option<&[u8]>) -> Option<Vec<u8>> {
    use std::os::unix::ffi::OsStrExt as _;
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).unwrap();
    // SAFETY: valid C strings and buffers.
    unsafe {
        if let Some(v) = value {
            let r = libc::setxattr(c.as_ptr(), name.as_ptr(), v.as_ptr().cast(), v.len(), 0);
            return (r == 0).then(Vec::new);
        }
        let mut buf = [0u8; 256];
        let n = libc::getxattr(
            c.as_ptr(),
            name.as_ptr(),
            buf.as_mut_ptr().cast(),
            buf.len(),
        );
        (n >= 0).then(|| buf[..n as usize].to_vec())
    }
}

#[cfg(target_os = "linux")]
#[test]
fn extended_attributes_and_acls_survive() {
    let d = Dir::new("xattr");
    let p = d.join("a.ex");
    fs::write(&p, "a").unwrap();
    if xattr(&p, c"user.iridis", Some(b"tag")).is_none() {
        eprintln!("no user xattrs on this file system");
        return;
    }
    let acl = std::process::Command::new("setfacl")
        .args(["-m", "u:65534:rw"])
        .arg(&p)
        .status()
        .is_ok_and(|s| s.success());
    let w = ide_write::write(&p, b"b", &OPTS).unwrap();
    assert_eq!(w.how, How::Renamed);
    assert_eq!(
        xattr(&p, c"user.iridis", None).as_deref(),
        Some(&b"tag"[..])
    );
    if acl {
        let out = std::process::Command::new("getfacl")
            .arg(&p)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            text.contains("user:65534:rw") || text.contains("user:nobody:rw"),
            "{text}"
        );
    } else {
        eprintln!("setfacl unavailable: ACLs not checked");
    }
}

/// Hardening Q (finding 5): `.<name>.<tag>-<pid>-<seq>` adds about 23 bytes, so a file whose
/// name is near the 255-byte limit could not be saved ("File name too long"). The name part
/// of the temporary file is shortened (a prefix and a hash) when the whole would not fit.
#[test]
fn a_file_with_a_long_name_can_be_saved() {
    let d = Dir::new("long-name");
    for len in [200usize, 230, 240, 251] {
        let name = format!("{}.ex", "n".repeat(len));
        let p = d.join(&name);
        fs::write(&p, "old\n").unwrap();
        let w = ide_write::write(&p, b"new\n", &Options::new("iridis-settings"))
            .unwrap_or_else(|e| panic!("{len}-byte name: {e}"));
        assert_eq!(w.how, How::Renamed);
        assert_eq!(fs::read_to_string(&p).unwrap(), "new\n");
        // The temporary name stays within the limit and is gone after the write.
        let t = ide_write::temp_path(&p, "iridis-settings");
        let tn = t.file_name().unwrap().len();
        assert!(tn <= 255, "{len}: a {tn}-byte temporary name");
        assert_eq!(d.names(), std::slice::from_ref(&name));
        fs::remove_file(&p).unwrap();
    }
    // A multi-byte name is cut on a character boundary.
    let name = format!("{}.ex", "é".repeat(125));
    let p = d.join(&name);
    ide_write::write(&p, b"x", &OPTS).unwrap();
    assert_eq!(fs::read(&p).unwrap(), b"x");
}
