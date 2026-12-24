//! The open-file limit is raised at start (ZED-23, ADR 1150). Its own binary: it changes the
//! process's limit.

#![allow(clippy::disallowed_macros)] // HOT-OK: tests only

/// Main kept whatever limit the launch gave (256 for a Finder launch on macOS), so a big
/// project with a language server, terminals and git ran out of descriptors ("too many open
/// files"). Now the soft limit is raised to `OPEN_FILES_WANTED` or the hard limit.
#[cfg(unix)]
#[test]
fn a_low_open_file_limit_is_raised_but_never_lowered() {
    let get = || {
        let mut l = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        assert_eq!(unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut l) }, 0);
        l
    };
    let start = get();
    let hard = start.rlim_max;
    // A Finder launch's limit.
    let low = libc::rlimit {
        rlim_cur: 256.min(start.rlim_max),
        rlim_max: start.rlim_max,
    };
    assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &low) }, 0);
    let (before, after) = ide_proc::raise_open_file_limit().expect("the limit is readable");
    assert_eq!(before, low.rlim_cur);
    let want = ide_proc::OPEN_FILES_WANTED.min(hard);
    assert_eq!(after, want);
    assert_eq!(get().rlim_cur, want);
    assert_eq!(
        get().rlim_max,
        start.rlim_max,
        "the hard limit is untouched"
    );
    // Already higher: left alone.
    let (b, a) = ide_proc::raise_open_file_limit().unwrap();
    assert_eq!((b, a), (want, want));
    assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &start) }, 0);
}
