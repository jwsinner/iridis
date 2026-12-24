//! Unix pseudo-terminals.

use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};

use crate::PtySize;

/// The IDE side of a PTY.
pub(crate) struct PtyMaster {
    file: File,
}

fn winsize(size: PtySize) -> libc::winsize {
    libc::winsize {
        ws_row: size.rows,
        ws_col: size.cols,
        ws_xpixel: 0,
        ws_ypixel: 0,
    }
}

/// Opens a PTY pair with close-on-exec set on both ends, so concurrently spawned children
/// never inherit them (an inherited slave would keep the terminal open after our session
/// exits, and readers would never see end of output).
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(crate) fn open(size: PtySize) -> io::Result<(PtyMaster, File)> {
    // SAFETY: standard posix_openpt/grantpt/unlockpt/ptsname_r sequence; every returned
    // descriptor is immediately owned by a File.
    unsafe {
        let m = libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC);
        if m < 0 {
            return Err(io::Error::last_os_error());
        }
        let master = File::from_raw_fd(m);
        if libc::grantpt(m) != 0 || libc::unlockpt(m) != 0 {
            return Err(io::Error::last_os_error());
        }
        let mut name = [0 as libc::c_char; 128];
        let rc = libc::ptsname_r(m, name.as_mut_ptr(), name.len());
        if rc != 0 {
            return Err(io::Error::from_raw_os_error(rc));
        }
        let s = libc::open(
            name.as_ptr(),
            libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC,
        );
        if s < 0 {
            return Err(io::Error::last_os_error());
        }
        let slave = File::from_raw_fd(s);
        let ws = winsize(size);
        if libc::ioctl(m, libc::TIOCSWINSZ as _, &ws) == -1 {
            return Err(io::Error::last_os_error());
        }
        Ok((PtyMaster { file: master }, slave))
    }
}

/// macOS has no `O_CLOEXEC` for `posix_openpt`; `openpty` followed by `FD_CLOEXEC` leaves a
/// tiny window in which a concurrent fork could inherit the descriptors.
#[cfg(target_os = "macos")]
pub(crate) fn open(size: PtySize) -> io::Result<(PtyMaster, File)> {
    let mut m = -1;
    let mut s = -1;
    let mut ws = winsize(size);
    // SAFETY: out-pointers are valid; descriptors are immediately owned by Files.
    unsafe {
        if libc::openpty(
            &mut m,
            &mut s,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut ws,
        ) != 0
        {
            return Err(io::Error::last_os_error());
        }
        let master = File::from_raw_fd(m);
        let slave = File::from_raw_fd(s);
        for fd in [m, s] {
            if libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) == -1 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok((PtyMaster { file: master }, slave))
    }
}

impl PtyMaster {
    pub(crate) fn reader(&self) -> io::Result<PtyRead> {
        Ok(PtyRead {
            file: self.file.try_clone()?,
        })
    }

    pub(crate) fn writer(&self) -> io::Result<PtyWrite> {
        Ok(PtyWrite {
            file: self.file.try_clone()?,
        })
    }

    pub(crate) fn write_all(&self, bytes: &[u8]) -> io::Result<()> {
        (&self.file).write_all(bytes)
    }

    /// The terminal's foreground process group (`tcgetpgrp` on the IDE side, which Linux
    /// and macOS answer for the session's terminal).
    pub(crate) fn foreground_group(&self) -> io::Result<u32> {
        // SAFETY: a valid descriptor; no pointers.
        let g = unsafe { libc::tcgetpgrp(self.file.as_raw_fd()) };
        if g == -1 {
            return Err(io::Error::last_os_error());
        }
        Ok(g as u32)
    }

    pub(crate) fn resize(&self, size: PtySize) -> io::Result<()> {
        let ws = winsize(size);
        // SAFETY: valid fd and winsize pointer.
        if unsafe { libc::ioctl(self.file.as_raw_fd(), libc::TIOCSWINSZ as _, &ws) } == -1 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

/// Reads terminal output. Linux reports `EIO` once the last slave descriptor closes; that
/// is end of output, so it is mapped to `Ok(0)`.
pub(crate) struct PtyRead {
    file: File,
}

impl Read for PtyRead {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self.file.read(buf) {
            Err(e) if e.raw_os_error() == Some(libc::EIO) => Ok(0),
            other => other,
        }
    }
}

/// Writes terminal input.
pub(crate) struct PtyWrite {
    file: File,
}

impl Write for PtyWrite {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.file.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}
