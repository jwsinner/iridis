//! Delete to the trash and restore (ADRs 1090, 1091): the freedesktop.org Trash spec on
//! Linux. Every test uses a scratch home trash (`Trash::at`), never the user's.

#![cfg(any(target_os = "linux", target_os = "android"))]
#![allow(clippy::disallowed_macros)] // HOT-OK: tests only

mod common;

use std::fs;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};

use common::TempDir;
use ide_fs::delete::{RestoreError, RestoreTo, Trash, TrashError, request_delete};

/// A project dir and a scratch home trash on the same file system.
fn setup() -> (TempDir, PathBuf, Trash) {
    let d = TempDir::new();
    let project = d.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let trash = Trash::at(d.path().join("data/Trash"));
    (d, project, trash)
}

/// The `Path=` and `DeletionDate=` lines of an info file, `Path` decoded.
fn info_of(info: &Path) -> (PathBuf, String) {
    let text = fs::read_to_string(info).unwrap();
    assert!(text.starts_with("[Trash Info]\n"), "{text}");
    let mut path = None;
    let mut date = None;
    for l in text.lines() {
        if let Some(v) = l.strip_prefix("Path=") {
            path = Some(decode(v));
        }
        if let Some(v) = l.strip_prefix("DeletionDate=") {
            date = Some(v.to_owned());
        }
    }
    (path.expect("Path"), date.expect("DeletionDate"))
}

fn decode(s: &str) -> PathBuf {
    use std::os::unix::ffi::OsStringExt as _;
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            out.push(u8::from_str_radix(&s[i + 1..i + 3], 16).unwrap());
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    PathBuf::from(std::ffi::OsString::from_vec(out))
}

#[test]
fn a_file_goes_to_the_home_trash_and_comes_back() {
    let (_d, project, trash) = setup();
    let f = project.join("user.ex");
    fs::write(&f, "defmodule User do\nend\n").unwrap();
    let req = request_delete(&f).unwrap();
    let item = req.trash(&trash).unwrap();
    assert!(!f.exists(), "gone from the project");
    let home = trash.home_trash().unwrap();
    assert_eq!(item.trashed_path(), home.join("files/user.ex"));
    let info = item.info_path().unwrap();
    assert_eq!(info, home.join("info/user.ex.trashinfo"));
    let (path, date) = info_of(info);
    assert_eq!(path, f, "absolute Path in the home trash");
    assert_eq!(date.len(), 19, "YYYY-MM-DDThh:mm:ss: {date}");
    // The trash folders are private.
    for d in [home.to_path_buf(), home.join("files"), home.join("info")] {
        assert_eq!(fs::metadata(&d).unwrap().mode() & 0o777, 0o700, "{d:?}");
    }
    let back = trash.restore(&item, RestoreTo::Original).unwrap();
    assert_eq!(back, f);
    assert_eq!(fs::read_to_string(&f).unwrap(), "defmodule User do\nend\n");
    assert!(!info.exists(), "the record goes with it");
    assert!(!item.in_trash());
}

#[test]
fn a_folder_goes_whole_and_comes_back_whole() {
    let (_d, project, trash) = setup();
    let lib = project.join("lib");
    fs::create_dir_all(lib.join("deep/er")).unwrap();
    fs::write(lib.join("a.ex"), "a").unwrap();
    fs::write(lib.join("deep/er/b.ex"), "b").unwrap();
    let req = request_delete(&lib).unwrap();
    assert_eq!((req.files, req.dirs), (2, 2));
    let item = req.trash(&trash).unwrap();
    assert!(item.is_dir);
    assert!(!lib.exists());
    assert_eq!(
        fs::read_to_string(item.trashed_path().join("deep/er/b.ex")).unwrap(),
        "b"
    );
    trash.restore(&item, RestoreTo::Original).unwrap();
    assert_eq!(fs::read_to_string(lib.join("deep/er/b.ex")).unwrap(), "b");
    assert_eq!(fs::read_to_string(lib.join("a.ex")).unwrap(), "a");
}

#[test]
fn a_symlink_is_trashed_as_the_link_and_its_target_is_untouched() {
    let (_d, project, trash) = setup();
    let target = project.join("real.ex");
    fs::write(&target, "real").unwrap();
    let dir_target = project.join("real_dir");
    fs::create_dir(&dir_target).unwrap();
    fs::write(dir_target.join("inside.ex"), "inside").unwrap();
    let link = project.join("link.ex");
    let dir_link = project.join("link_dir");
    symlink(&target, &link).unwrap();
    symlink(&dir_target, &dir_link).unwrap();
    for (l, t) in [(&link, &target), (&dir_link, &dir_target)] {
        let req = request_delete(l).unwrap();
        assert!(req.is_symlink);
        let item = req.trash(&trash).unwrap();
        assert!(!item.is_dir, "a link to a folder is not a folder");
        assert!(fs::symlink_metadata(l).is_err(), "the link is gone");
        assert!(t.exists(), "the target is untouched");
        let m = fs::symlink_metadata(item.trashed_path()).unwrap();
        assert!(
            m.file_type().is_symlink(),
            "the trash holds the link itself"
        );
        trash.restore(&item, RestoreTo::Original).unwrap();
        assert_eq!(fs::read_link(l).unwrap(), *t);
    }
    assert_eq!(fs::read_to_string(&target).unwrap(), "real");
    assert_eq!(
        fs::read_to_string(dir_target.join("inside.ex")).unwrap(),
        "inside"
    );
}

#[test]
fn odd_names_are_recorded_exactly() {
    let (_d, project, trash) = setup();
    for name in [
        "with space.ex",
        "naïve 日本.ex",
        "100% done.ex",
        "#hash?&=.exs",
        ".formatter.exs",
    ] {
        let f = project.join(name);
        fs::write(&f, name).unwrap();
        let item = trash.put(&f).unwrap();
        assert_eq!(item.trashed_path().file_name().unwrap(), name);
        let raw = fs::read_to_string(item.info_path().unwrap()).unwrap();
        let line = raw.lines().find(|l| l.starts_with("Path=")).unwrap();
        assert!(line.is_ascii() && !line.contains(' '), "escaped: {line}");
        assert_eq!(info_of(item.info_path().unwrap()).0, f);
        trash.restore(&item, RestoreTo::Original).unwrap();
        assert_eq!(fs::read_to_string(&f).unwrap(), name);
    }
}

#[test]
fn a_name_already_in_the_trash_gets_a_number() {
    let (_d, project, trash) = setup();
    let mut items = Vec::new();
    for (i, sub) in ["a", "b", "c"].iter().enumerate() {
        let dir = project.join(sub);
        fs::create_dir(&dir).unwrap();
        let f = dir.join("same.ex");
        fs::write(&f, format!("{i}")).unwrap();
        items.push(trash.put(&f).unwrap());
    }
    let names: Vec<String> = items
        .iter()
        .map(|i| {
            i.trashed_path()
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(names, ["same.ex", "same.ex.2", "same.ex.3"]);
    for (i, item) in items.iter().enumerate().rev() {
        let back = trash.restore(item, RestoreTo::Original).unwrap();
        assert_eq!(fs::read_to_string(back).unwrap(), format!("{i}"));
    }
}

#[test]
fn an_occupied_original_path_is_never_overwritten() {
    let (_d, project, trash) = setup();
    let f = project.join("router.ex");
    fs::write(&f, "old").unwrap();
    let item = trash.put(&f).unwrap();
    fs::write(&f, "new one").unwrap();
    match trash.restore(&item, RestoreTo::Original) {
        Err(RestoreError::Occupied(p)) => assert_eq!(p, f),
        other => panic!("{other:?}"),
    }
    assert_eq!(fs::read_to_string(&f).unwrap(), "new one", "kept");
    assert!(item.in_trash(), "still in the trash");
    let beside = trash.restore(&item, RestoreTo::Beside).unwrap();
    assert_eq!(beside, project.join("router (restored).ex"));
    assert_eq!(fs::read_to_string(&beside).unwrap(), "old");
    // Again, with both names taken: the next free one.
    let item = trash.put(&f).unwrap();
    fs::write(&f, "third").unwrap();
    let again = trash.restore(&item, RestoreTo::Beside).unwrap();
    assert_eq!(again, project.join("router (restored 2).ex"));
    assert_eq!(fs::read_to_string(&again).unwrap(), "new one");
    // Folders and dot-files.
    assert_eq!(
        ide_fs::delete::free_beside(&project.join("lib")),
        project.join("lib (restored)")
    );
    assert_eq!(
        ide_fs::delete::free_beside(&project.join(".env")),
        project.join(".env (restored)")
    );
}

#[test]
fn restore_after_the_trash_was_emptied_says_so() {
    let (_d, project, trash) = setup();
    let f = project.join("gone.ex");
    fs::write(&f, "x").unwrap();
    let item = trash.put(&f).unwrap();
    // The user empties the trash in the file manager.
    fs::remove_file(item.trashed_path()).unwrap();
    assert!(matches!(
        trash.restore(&item, RestoreTo::Original),
        Err(RestoreError::Gone)
    ));
    assert!(!f.exists());
}

#[test]
fn restore_makes_missing_folders_again() {
    let (_d, project, trash) = setup();
    let dir = project.join("lib/accounts");
    fs::create_dir_all(&dir).unwrap();
    let f = dir.join("user.ex");
    fs::write(&f, "u").unwrap();
    let item = trash.put(&f).unwrap();
    fs::remove_dir_all(project.join("lib")).unwrap();
    trash.restore(&item, RestoreTo::Original).unwrap();
    assert_eq!(fs::read_to_string(&f).unwrap(), "u");
}

#[test]
fn a_missing_item_is_gone_not_unavailable() {
    let (_d, project, trash) = setup();
    assert_eq!(
        trash.put(&project.join("nope.ex")).unwrap_err(),
        TrashError::Gone
    );
}

#[test]
fn another_mount_uses_its_own_trash_with_relative_paths() {
    let d = TempDir::new();
    let mount = d.path().join("usb");
    let project = mount.join("work/project");
    fs::create_dir_all(&project).unwrap();
    let trash = Trash::at(d.path().join("home-data/Trash")).with_mount(mount.clone());
    let uid = fs::metadata(d.path()).unwrap().uid();

    // No administrator's .Trash: $topdir/.Trash-$uid, made private.
    let f = project.join("a b.ex");
    fs::write(&f, "a").unwrap();
    let item = trash.put(&f).unwrap();
    let own = mount.join(format!(".Trash-{uid}"));
    assert_eq!(item.trashed_path(), own.join("files/a b.ex"));
    assert_eq!(fs::metadata(&own).unwrap().mode() & 0o777, 0o700);
    assert_eq!(
        info_of(item.info_path().unwrap()).0,
        Path::new("work/project/a b.ex"),
        "Path relative to the top directory"
    );
    assert!(
        !d.path().join("home-data/Trash/files").exists(),
        "the home trash is not used for another mount"
    );
    trash.restore(&item, RestoreTo::Original).unwrap();
    assert_eq!(fs::read_to_string(&f).unwrap(), "a");

    // A .Trash without the sticky bit is not the administrator's: still .Trash-$uid.
    let admin = mount.join(".Trash");
    fs::create_dir(&admin).unwrap();
    fs::set_permissions(&admin, fs::Permissions::from_mode(0o777)).unwrap();
    let item = trash.put(&f).unwrap();
    assert!(item.trashed_path().starts_with(&own));
    trash.restore(&item, RestoreTo::Original).unwrap();

    // Sticky: $topdir/.Trash/$uid.
    fs::set_permissions(&admin, fs::Permissions::from_mode(0o1777)).unwrap();
    let item = trash.put(&f).unwrap();
    assert_eq!(
        item.trashed_path(),
        admin.join(uid.to_string()).join("files/a b.ex")
    );
    trash.restore(&item, RestoreTo::Original).unwrap();

    // A .Trash that is a symlink is never used.
    fs::remove_dir_all(&admin).unwrap();
    let elsewhere = d.path().join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    fs::set_permissions(&elsewhere, fs::Permissions::from_mode(0o1777)).unwrap();
    symlink(&elsewhere, &admin).unwrap();
    let item = trash.put(&f).unwrap();
    assert!(item.trashed_path().starts_with(&own));
    assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);
    trash.restore(&item, RestoreTo::Original).unwrap();
}

fn is_root() -> bool {
    // SAFETY: geteuid has no preconditions.
    unsafe { libc::geteuid() == 0 }
}

#[test]
fn no_usable_trash_changes_nothing_and_permanent_delete_still_works() {
    if is_root() {
        eprintln!("skipped: root ignores permissions");
        return;
    }
    let d = TempDir::new();
    let mount = d.path().join("readonly-mount");
    fs::create_dir_all(mount.join("dir")).unwrap();
    let f = mount.join("dir/keep.ex");
    fs::write(&f, "keep").unwrap();
    fs::set_permissions(&mount, fs::Permissions::from_mode(0o555)).unwrap();
    let trash = Trash::at(d.path().join("home/Trash")).with_mount(mount.clone());
    let req = request_delete(&f).unwrap();
    let err = req.trash(&trash).unwrap_err();
    assert!(
        matches!(&err, TrashError::Unavailable(why) if why.contains("no trash")),
        "{err:?}"
    );
    assert_eq!(fs::read_to_string(&f).unwrap(), "keep", "nothing changed");
    // The user said "Delete Permanently".
    req.delete_permanently().unwrap();
    assert!(!f.exists());
    fs::set_permissions(&mount, fs::Permissions::from_mode(0o755)).unwrap();

    // A folder the user cannot write: the rename is refused; nothing changes.
    let (_d2, project, trash) = setup();
    let locked = project.join("locked");
    fs::create_dir(&locked).unwrap();
    let g = locked.join("g.ex");
    fs::write(&g, "g").unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
    let err = trash.put(&g).unwrap_err();
    assert!(matches!(err, TrashError::Unavailable(_)), "{err:?}");
    assert!(g.exists());
    let info = trash.home_trash().unwrap().join("info");
    assert_eq!(
        fs::read_dir(&info).unwrap().count(),
        0,
        "no info file left behind"
    );
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
}

/// A real second file system: `/dev/shm` (tmpfs) when it is another device than the temp
/// dir. Its `.Trash-$uid` is made and removed by the test (skipped if one exists).
#[test]
fn a_real_tmpfs_mount_gets_its_own_trash() {
    let shm = Path::new("/dev/shm");
    let d = TempDir::new();
    let (Ok(a), Ok(b)) = (fs::metadata(shm), fs::metadata(d.path())) else {
        eprintln!("skipped: no /dev/shm");
        return;
    };
    let uid = b.uid();
    let own = shm.join(format!(".Trash-{uid}"));
    if a.dev() == b.dev() || own.exists() || fs::metadata(shm).unwrap().permissions().readonly() {
        eprintln!("skipped: /dev/shm is not a separate, unused mount");
        return;
    }
    let dir = shm.join(format!("hj-trash-test-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let f = dir.join("on tmpfs.ex");
    fs::write(&f, "tmp").unwrap();
    let trash = Trash::at(d.path().join("data/Trash"));
    let r = trash.put(&f);
    let check = || -> Result<(), String> {
        let item = r.as_ref().map_err(|e| e.to_string())?;
        if !item.trashed_path().starts_with(&own) {
            return Err(format!("not in {own:?}: {:?}", item.trashed_path()));
        }
        let (p, _) = info_of(item.info_path().unwrap());
        if p != Path::new(&format!("hj-trash-test-{}/on tmpfs.ex", std::process::id())) {
            return Err(format!("Path {p:?}"));
        }
        trash
            .restore(item, RestoreTo::Original)
            .map_err(|e| e.to_string())?;
        if fs::read_to_string(&f).map_err(|e| e.to_string())? != "tmp" {
            return Err("content".into());
        }
        Ok(())
    };
    let result = check();
    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&own);
    result.unwrap();
    assert!(
        !d.path().join("data/Trash/files").exists(),
        "never copied to the home trash"
    );
}

/// ADR 1400: the file a save left at its document's old name goes to the trash (restorable),
/// and only a regular file does: a link or a folder there is refused and left.
#[test]
fn a_saves_stray_goes_to_the_trash_and_only_a_file_does() {
    let (_d, project, trash) = setup();
    let stray = project.join("a.ex");
    fs::write(&stray, "saved\n").unwrap();
    trash.put_stray(&stray).unwrap();
    assert!(!stray.exists());
    let files = _d.path().join("data/Trash/files/a.ex");
    assert_eq!(fs::read_to_string(files).unwrap(), "saved\n");
    assert_eq!(
        trash.put_stray(&stray).unwrap_err().kind(),
        std::io::ErrorKind::NotFound
    );
    fs::write(project.join("b.ex"), "b\n").unwrap();
    symlink("b.ex", &stray).unwrap();
    assert!(trash.put_stray(&stray).is_err());
    assert!(fs::symlink_metadata(&stray).is_ok(), "the link was taken");
    let dir = project.join("lib");
    fs::create_dir(&dir).unwrap();
    assert!(trash.put_stray(&dir).is_err());
    assert!(dir.is_dir());
}
