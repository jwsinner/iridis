//! ConPTY (Windows 10 1809+): pseudoconsole creation and process launch.

use std::fs::File;
use std::io::{self, Read, Write};
use std::mem::size_of;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{HANDLE, S_OK};
use windows_sys::Win32::System::Console::{
    COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, ResizePseudoConsole,
};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::{
    CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
    EXTENDED_STARTUPINFO_PRESENT, InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION, ResumeThread, STARTF_USESTDHANDLES,
    STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute,
};

use super::{Handle, KILLED_EXIT_CODE, check, cmdline};
use crate::PtySize;
use crate::spec::CommandSpec;

/// A pseudoconsole handle. Dropping it closes the pseudoconsole on a background thread
/// (older Windows builds block in `ClosePseudoConsole` until clients exit and the output
/// pipe is drained).
pub(crate) struct PseudoConsole {
    hpc: HPCON,
}

fn coord(size: PtySize) -> COORD {
    COORD {
        X: size.cols.min(i16::MAX as u16) as i16,
        Y: size.rows.min(i16::MAX as u16) as i16,
    }
}

fn pipe() -> io::Result<(File, File)> {
    let mut r: HANDLE = null_mut();
    let mut w: HANDLE = null_mut();
    // SAFETY: out-pointers valid; null attributes make the handles non-inheritable.
    check(unsafe { CreatePipe(&mut r, &mut w, null(), 0) })?;
    // SAFETY: both handles were just created and are owned by nobody else.
    unsafe {
        Ok((
            File::from(OwnedHandle::from_raw_handle(r as _)),
            File::from(OwnedHandle::from_raw_handle(w as _)),
        ))
    }
}

impl PseudoConsole {
    pub(crate) fn open(size: PtySize) -> io::Result<(Self, PtyMaster)> {
        let (in_read, in_write) = pipe()?;
        let (out_read, out_write) = pipe()?;
        let mut hpc: HPCON = 0;
        use std::os::windows::io::AsRawHandle;
        // SAFETY: valid pipe handles and out-pointer.
        let hr = unsafe {
            CreatePseudoConsole(
                coord(size),
                in_read.as_raw_handle() as HANDLE,
                out_write.as_raw_handle() as HANDLE,
                0,
                &mut hpc,
            )
        };
        if hr != S_OK {
            return Err(io::Error::from_raw_os_error(hr));
        }
        // The pseudoconsole host duplicated its ends; close ours so EOF propagates.
        drop(in_read);
        drop(out_write);
        Ok((
            Self { hpc },
            PtyMaster {
                input: in_write,
                output: out_read,
            },
        ))
    }

    pub(crate) fn resize(&self, size: PtySize) -> io::Result<()> {
        // SAFETY: valid pseudoconsole handle.
        let hr = unsafe { ResizePseudoConsole(self.hpc, coord(size)) };
        if hr != S_OK {
            return Err(io::Error::from_raw_os_error(hr));
        }
        Ok(())
    }

    /// Closes the pseudoconsole (CTRL_CLOSE_EVENT to its clients) without blocking.
    pub(crate) fn close_in_background(self) {
        drop(self);
    }
}

impl Drop for PseudoConsole {
    fn drop(&mut self) {
        let hpc = self.hpc;
        // SAFETY: we own the handle and close it exactly once.
        let spawned = std::thread::Builder::new()
            .name("ide-proc-conpty-close".into())
            .spawn(move || unsafe { ClosePseudoConsole(hpc) });
        if spawned.is_err() {
            // SAFETY: as above, on this thread as a fallback.
            unsafe { ClosePseudoConsole(hpc) };
        }
    }
}

/// Attribute list holding the pseudoconsole attribute; deleted on drop.
struct AttrList {
    buf: Vec<usize>,
}

impl AttrList {
    fn with_pseudoconsole(con: &PseudoConsole) -> io::Result<Self> {
        let mut size = 0usize;
        // SAFETY: size query; failure with ERROR_INSUFFICIENT_BUFFER is expected.
        unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut size) };
        let mut list = Self {
            buf: vec![0usize; size.div_ceil(size_of::<usize>()).max(1)],
        };
        // SAFETY: the buffer is at least `size` bytes.
        check(unsafe { InitializeProcThreadAttributeList(list.ptr(), 1, 0, &mut size) })?;
        // SAFETY: for this attribute the value *is* the HPCON (per the ConPTY docs).
        let r = check(unsafe {
            UpdateProcThreadAttribute(
                list.ptr(),
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                con.hpc as *const core::ffi::c_void,
                size_of::<HPCON>(),
                null_mut(),
                null(),
            )
        });
        if let Err(e) = r {
            // SAFETY: initialized above.
            unsafe { DeleteProcThreadAttributeList(list.ptr()) };
            list.buf.clear();
            return Err(e);
        }
        Ok(list)
    }

    fn ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.buf.as_mut_ptr().cast()
    }
}

impl Drop for AttrList {
    fn drop(&mut self) {
        if !self.buf.is_empty() {
            // SAFETY: initialized in `with_pseudoconsole`.
            unsafe { DeleteProcThreadAttributeList(self.ptr()) };
        }
    }
}

/// Creates the root process attached to `con`, suspended; `assign` places it in the job
/// before it is resumed.
pub(crate) fn create_process(
    spec: &CommandSpec,
    con: &PseudoConsole,
    assign: impl FnOnce(HANDLE) -> io::Result<()>,
) -> io::Result<(Handle, u32)> {
    let program = cmdline::resolve_program(spec)?;
    let (app, mut cmd_line) = cmdline::command_line(&program, &spec.args)?;
    let app = cmdline::wide(app.as_os_str())?;
    let env = cmdline::env_block(spec)?;
    let cwd = spec
        .cwd
        .as_ref()
        .map(|d| cmdline::wide(d.as_os_str()))
        .transpose()?;
    let mut attrs = AttrList::with_pseudoconsole(con)?;

    // SAFETY: zeroed is valid for these plain C structs.
    let mut si: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
    si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    // Standard handles flagged but left null: the child must not pick up the IDE's own
    // (possibly redirected) handles; its console handles come from the pseudoconsole.
    si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    si.lpAttributeList = attrs.ptr();
    // SAFETY: as above.
    let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: all pointers reference live, NUL-terminated buffers for the call's duration;
    // no handles are inherited.
    check(unsafe {
        CreateProcessW(
            app.as_ptr(),
            cmd_line.as_mut_ptr(),
            null(),
            null(),
            0,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | CREATE_SUSPENDED,
            env.as_ptr().cast(),
            cwd.as_ref().map_or(null(), |c| c.as_ptr()),
            &si.StartupInfo,
            &mut pi,
        )
    })?;
    let process = Handle(pi.hProcess);
    let thread = Handle(pi.hThread);
    let started = assign(process.raw()).and_then(|()| {
        // SAFETY: valid thread handle.
        if unsafe { ResumeThread(thread.raw()) } == u32::MAX {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    });
    if let Err(e) = started {
        // SAFETY: valid process handle; the process never ran.
        unsafe { TerminateProcess(process.raw(), KILLED_EXIT_CODE) };
        return Err(e);
    }
    Ok((process, pi.dwProcessId))
}

/// The IDE side of a ConPTY: input pipe (write) and output pipe (read).
pub(crate) struct PtyMaster {
    input: File,
    output: File,
}

impl PtyMaster {
    pub(crate) fn reader(&self) -> io::Result<PtyRead> {
        Ok(PtyRead {
            file: self.output.try_clone()?,
        })
    }

    pub(crate) fn writer(&self) -> io::Result<PtyWrite> {
        Ok(PtyWrite {
            file: self.input.try_clone()?,
        })
    }

    pub(crate) fn write_all(&self, bytes: &[u8]) -> io::Result<()> {
        (&self.input).write_all(bytes)
    }
}

/// Reads pseudoconsole output; a broken pipe (host gone) is end of output.
pub(crate) struct PtyRead {
    file: File,
}

impl Read for PtyRead {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self.file.read(buf) {
            Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(0),
            other => other,
        }
    }
}

/// Writes pseudoconsole input.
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
