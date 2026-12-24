//! Windows: Job Objects, console control events, ConPTY, priority classes.
//!
//! Every owned tree gets a Job Object with `KILL_ON_JOB_CLOSE`. The root is created
//! suspended, assigned to the job, then resumed, so it cannot start a child outside the
//! job. Descendants inherit job membership.

mod cmdline;
mod pty;

use std::ffi::OsString;
use std::io;
use std::mem::size_of;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout};
use std::ptr::{null, null_mut};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_INVALID_PARAMETER, ERROR_MORE_DATA, GetLastError, HANDLE, HWND, LPARAM,
    WAIT_OBJECT_0,
};
use windows_sys::Win32::System::Console::{
    CTRL_BREAK_EVENT, GenerateConsoleCtrlEvent, GetConsoleWindow,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
    JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_BASIC_PROCESS_ID_LIST, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectBasicProcessIdList, JobObjectExtendedLimitInformation, QueryInformationJobObject,
    SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::Threading::{
    BELOW_NORMAL_PRIORITY_CLASS, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, CREATE_SUSPENDED,
    GetExitCodeProcess, GetPriorityClass, IDLE_PRIORITY_CLASS, INFINITE, NORMAL_PRIORITY_CLASS,
    OpenProcess, OpenThread, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SET_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, QueryFullProcessImageNameW,
    ResumeThread, SetPriorityClass, THREAD_SUSPEND_RESUME, TerminateProcess, WaitForSingleObject,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE,
};

use super::{Member, is_never_owned};
use crate::record::ExitInfo;
use crate::spec::{CommandSpec, std_stdio};
use crate::{Priority, PtySize};

pub(crate) use pty::{PtyMaster, PtyRead, PtyWrite};

/// Exit code given to processes killed by a forced stop (matches `std::process::Child::kill`).
const KILLED_EXIT_CODE: u32 = 1;

/// An owned kernel handle, closed on drop.
pub(crate) struct Handle(HANDLE);

// SAFETY: kernel handles are process-wide and usable from any thread.
unsafe impl Send for Handle {}
// SAFETY: as above; all operations used on shared handles are thread-safe kernel calls.
unsafe impl Sync for Handle {}

impl Handle {
    /// Wraps a handle returned by an API that signals failure with null.
    fn from_nullable(h: HANDLE) -> io::Result<Self> {
        if h.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(h))
        }
    }

    pub(crate) fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: we own the handle.
        unsafe { CloseHandle(self.0) };
    }
}

fn check(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// The root process of an owned tree.
pub(crate) enum Leader {
    /// Spawned by `std::process::Command` (pipe mode).
    Std(Child),
    /// Spawned by our own `CreateProcessW` (PTY mode).
    Raw { process: Handle, pid: u32 },
}

impl Leader {
    pub(crate) fn pid(&self) -> u32 {
        match self {
            Leader::Std(c) => c.id(),
            Leader::Raw { pid, .. } => *pid,
        }
    }

    pub(crate) fn try_wait(&mut self) -> io::Result<Option<ExitInfo>> {
        match self {
            Leader::Std(c) => Ok(c
                .try_wait()?
                .map(|s| ExitInfo::Code(s.code().unwrap_or(-1)))),
            Leader::Raw { process, .. } => raw_wait(process, 0),
        }
    }

    pub(crate) fn wait(&mut self) -> io::Result<ExitInfo> {
        match self {
            Leader::Std(c) => Ok(ExitInfo::Code(c.wait()?.code().unwrap_or(-1))),
            Leader::Raw { process, .. } => {
                raw_wait(process, INFINITE)?.ok_or_else(|| io::Error::other("process did not exit"))
            }
        }
    }
}

fn raw_wait(process: &Handle, ms: u32) -> io::Result<Option<ExitInfo>> {
    // SAFETY: valid process handle.
    if unsafe { WaitForSingleObject(process.raw(), ms) } != WAIT_OBJECT_0 {
        return Ok(None);
    }
    let mut code = 0u32;
    // SAFETY: valid handle and out-pointer.
    check(unsafe { GetExitCodeProcess(process.raw(), &mut code) })?;
    Ok(Some(ExitInfo::Code(code as i32)))
}

/// An owned tree: the processes in one Job Object.
pub(crate) struct Tree {
    job: Handle,
    leader: u32,
    /// Pseudoconsole of a PTY tree, until closed.
    pty: Option<pty::PseudoConsole>,
    /// Whether the root shares the IDE's console (so console control events can reach it).
    console_shared: bool,
}

/// Job limits: kill the tree when the IDE closes the job (including when the IDE crashes);
/// let processes that explicitly ask for `CREATE_BREAKAWAY_FROM_JOB` leave, the Windows
/// equivalent of `setsid` (detach by design); crash children without a WER dialog.
const JOB_LIMITS: u32 = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
    | JOB_OBJECT_LIMIT_BREAKAWAY_OK
    | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;

fn new_job() -> io::Result<Handle> {
    // SAFETY: null attributes and name are allowed.
    let job = Handle::from_nullable(unsafe { CreateJobObjectW(null(), null()) })?;
    set_job_limits(&job, JOB_LIMITS)?;
    Ok(job)
}

fn set_job_limits(job: &Handle, flags: u32) -> io::Result<()> {
    // SAFETY: zeroed is a valid value for this plain C struct.
    let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    info.BasicLimitInformation.LimitFlags = flags;
    // SAFETY: valid job handle; pointer and size describe `info`.
    check(unsafe {
        SetInformationJobObject(
            job.raw(),
            JobObjectExtendedLimitInformation,
            (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    })
}

impl Tree {
    pub(crate) fn members(&self) -> io::Result<Vec<Member>> {
        let pids = job_pids(&self.job)?;
        let mut out = Vec::with_capacity(pids.len());
        let mut unnamed = false;
        for pid in pids {
            let (name, console_host) = match probe(pid) {
                Probe::Gone => continue,
                Probe::Live(Some(image)) => image,
                Probe::Live(None) => {
                    unnamed = true;
                    (String::new(), false)
                }
            };
            out.push(Member {
                pid,
                group: 0,
                never_owned: is_never_owned(&name),
                console_host,
                escaped: false,
                start: 0,
                name,
            });
        }
        if unnamed {
            name_from_snapshot(&mut out);
        }
        Ok(out)
    }

    /// Same as `members`: job membership follows every descendant, so there is nothing to
    /// track between listings (the Unix side remembers `setsid` descendants here).
    pub(crate) fn refresh(&mut self) -> io::Result<Vec<Member>> {
        self.members()
    }

    /// Unix only: escaped members waiting for their graceful request. Never on Windows.
    pub(crate) fn escaped_pending(&self, _members: &[Member]) -> bool {
        false
    }

    /// The job record was finished; nothing to do on Windows (the job handle is released
    /// in `release`).
    pub(crate) fn finished(&mut self) {}

    pub(crate) fn graceful(&mut self, members: &[Member]) -> bool {
        if !members.iter().any(Member::owned) {
            return true;
        }
        if let Some(con) = self.pty.take() {
            // Closing the pseudoconsole sends CTRL_CLOSE_EVENT to every attached process,
            // like closing a console window. On older Windows builds the call blocks until
            // the clients exit, so it runs on its own thread.
            con.close_in_background();
            return true;
        }
        let mut delivered = false;
        // Only while the root lives is its PID certainly a live process-group ID: Windows
        // treats an ID that names no group like 0 and signals the whole console, which
        // would include the IDE itself. Not at all while epmd is in the job: a console
        // event reaches the whole group, and an epmd that shares the console (one not
        // started DETACHED_PROCESS like erl.exe's) would die of it. Same rule as Unix,
        // which then signals process by process instead of the group.
        let never_owned_in_job = members.iter().any(|m| m.never_owned);
        if self.console_shared
            && !never_owned_in_job
            && members.iter().any(|m| m.pid == self.leader)
        {
            // The root was created with CREATE_NEW_PROCESS_GROUP; its PID is the group ID.
            // SAFETY: plain call.
            delivered |= unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, self.leader) } != 0;
        }
        delivered |= close_windows(members);
        delivered
    }

    /// No-op: console events are not repeated (a second CTRL_BREAK would open the BEAM's
    /// break menu), and a pseudoconsole closes once.
    pub(crate) fn resend_graceful(&mut self, _members: &[Member]) {}

    /// Forced termination, then a wait of at most `settle` for the killed processes to be
    /// gone. `TerminateJobObject` and `TerminateProcess` only start termination
    /// ("asynchronous; it initiates termination and returns immediately", Microsoft's
    /// `TerminateProcess` docs), and a dying process leaves the job's PID list before its
    /// handle is signaled (observed on windows-2025: the list was empty while a killed `ping`
    /// still ran). Handles are opened before killing so a caller that then finds the tree
    /// empty does not find a survivor.
    pub(crate) fn force(&mut self, members: &[Member], settle: Duration) -> io::Result<()> {
        let epmd = members.iter().any(|m| m.never_owned);
        // With epmd in the job, everyone else is killed one by one and epmd keeps running.
        // A console host is left too: epmd may be its client, and it exits by itself once
        // its last client has. Otherwise the whole job is killed, console hosts included.
        let targets: Vec<Handle> = members
            .iter()
            .filter(|m| if epmd { m.owned() } else { !m.never_owned })
            .filter_map(|m| open_process(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, m.pid).ok())
            .collect();
        if epmd {
            for h in &targets {
                // SAFETY: valid handle with PROCESS_TERMINATE access; failure means it is
                // already exiting.
                unsafe { TerminateProcess(h.raw(), KILLED_EXIT_CODE) };
            }
        } else {
            // Atomic with respect to new children: the whole job dies at once.
            // SAFETY: valid job handle.
            check(unsafe { TerminateJobObject(self.job.raw(), KILLED_EXIT_CODE) })?;
        }
        let deadline = Instant::now() + settle;
        for h in &targets {
            let left = deadline.saturating_duration_since(Instant::now());
            let ms = u32::try_from(left.as_millis()).unwrap_or(u32::MAX);
            // SAFETY: valid handle with SYNCHRONIZE access.
            unsafe { WaitForSingleObject(h.raw(), ms) };
        }
        Ok(())
    }

    /// CTRL_BREAK_EVENT to the root's process group (pipe mode).
    pub(crate) fn interrupt(&self) -> io::Result<()> {
        // See `graceful`: never target a group ID that may no longer exist.
        if !process_alive(self.leader) {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "root process has exited",
            ));
        }
        // SAFETY: plain call.
        check(unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, self.leader) })
    }

    /// Called once the IDE is done with the tree. If a never-owned process (epmd) is still
    /// in the job, clear `KILL_ON_JOB_CLOSE` so closing the job handle does not kill it.
    pub(crate) fn release(&mut self, never_owned_remaining: bool) {
        if never_owned_remaining {
            let _ = set_job_limits(&self.job, JOB_LIMITS & !JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE);
        }
    }

    /// Processes a priority change applies to: every process in the job (job membership
    /// follows every descendant, including detached ones).
    pub(crate) fn priority_targets(&mut self) -> io::Result<Vec<Member>> {
        self.members()
    }

    pub(crate) fn raw_priority(&self) -> io::Result<RawPriority> {
        let h = open_process(PROCESS_QUERY_LIMITED_INFORMATION, self.leader)?;
        // SAFETY: valid handle.
        let class = unsafe { GetPriorityClass(h.raw()) };
        if class == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(class)
    }

    pub(crate) fn set_raw_priority(
        &self,
        members: &[Member],
        class: RawPriority,
    ) -> io::Result<()> {
        let mut first_err = None;
        for m in members.iter().filter(|m| m.owned()) {
            let r = open_process(PROCESS_SET_INFORMATION, m.pid)
                // SAFETY: valid handle.
                .and_then(|h| check(unsafe { SetPriorityClass(h.raw(), class) }));
            if let Err(e) = r
                && first_err.is_none()
                && process_alive(m.pid)
            {
                first_err = Some(e);
            }
        }
        first_err.map_or(Ok(()), Err)
    }
}

/// Owned trees die with the IDE on Windows without any helper: every job has
/// `KILL_ON_JOB_CLOSE`, and the kernel closes the IDE's job handles when it exits or crashes.
pub(crate) fn crash_cleanup_active() -> bool {
    true
}

/// Whether this process may undo a priority lowering: always on Windows, where any
/// process with `PROCESS_SET_INFORMATION` access may set NORMAL, BELOW_NORMAL or IDLE.
pub(crate) fn priority_restorable() -> bool {
    true
}

/// Priority class value.
pub(crate) type RawPriority = u32;

/// The priority class for a requested priority.
pub(crate) fn raw_for(p: Priority) -> RawPriority {
    match p {
        Priority::Normal => NORMAL_PRIORITY_CLASS,
        Priority::Low => BELOW_NORMAL_PRIORITY_CLASS,
        Priority::Idle => IDLE_PRIORITY_CLASS,
    }
}

/// Classifies a priority class.
pub(crate) fn classify(raw: RawPriority) -> Priority {
    match raw {
        IDLE_PRIORITY_CLASS => Priority::Idle,
        BELOW_NORMAL_PRIORITY_CLASS => Priority::Low,
        _ => Priority::Normal,
    }
}

fn open_process(access: u32, pid: u32) -> io::Result<Handle> {
    // SAFETY: plain call.
    Handle::from_nullable(unsafe { OpenProcess(access, 0, pid) })
}

fn process_alive(pid: u32) -> bool {
    // Waiting on a process handle needs SYNCHRONIZE access.
    let Ok(h) = open_process(PROCESS_SYNCHRONIZE, pid) else {
        return false;
    };
    // SAFETY: valid handle.
    unsafe { WaitForSingleObject(h.raw(), 0) != WAIT_OBJECT_0 }
}

/// PIDs of the processes currently in the job.
fn job_pids(job: &Handle) -> io::Result<Vec<u32>> {
    // Header is two u32s, then an array of ULONG_PTR.
    let mut slots = 64usize;
    loop {
        let mut buf = vec![0usize; slots + 2];
        let bytes = (buf.len() * size_of::<usize>()) as u32;
        let p = buf.as_mut_ptr().cast::<JOBOBJECT_BASIC_PROCESS_ID_LIST>();
        // SAFETY: the buffer is large enough for the header plus `slots` entries and is
        // suitably aligned for the struct (usize alignment).
        let ok = unsafe {
            QueryInformationJobObject(
                job.raw(),
                JobObjectBasicProcessIdList,
                p.cast(),
                bytes,
                null_mut(),
            )
        };
        // SAFETY: the header fields were written (or zero-initialized).
        let (assigned, listed) = unsafe {
            (
                (*p).NumberOfAssignedProcesses,
                (*p).NumberOfProcessIdsInList,
            )
        };
        if ok == 0 {
            // SAFETY: plain call.
            let err = unsafe { GetLastError() };
            if err != ERROR_MORE_DATA {
                return Err(io::Error::from_raw_os_error(err as i32));
            }
        }
        if ok != 0 && assigned <= listed {
            // SAFETY: `listed` entries follow the header inside `buf`.
            let ids = unsafe {
                std::slice::from_raw_parts(
                    std::ptr::addr_of!((*p).ProcessIdList).cast::<usize>(),
                    listed as usize,
                )
            };
            return Ok(ids.iter().map(|&id| id as u32).collect());
        }
        slots = (assigned as usize).max(slots * 2) + 16;
    }
}

/// What a PID from the job's list turned out to be.
enum Probe {
    /// Exited (or already gone). A terminated process can stay in the job's PID list while
    /// a handle to it is open (std's `Child` keeps the root's), so the list alone is not
    /// proof of life.
    Gone,
    /// Running; image name and console-host flag if the image could be queried.
    Live(Option<(String, bool)>),
}

fn probe(pid: u32) -> Probe {
    let h = match open_process(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, pid) {
        Ok(h) => h,
        // No such process any more.
        Err(e) if e.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) => return Probe::Gone,
        // Alive but not ours to open (e.g. access denied): keep it, name it from a snapshot.
        Err(_) => return Probe::Live(None),
    };
    // SAFETY: valid handle with SYNCHRONIZE access.
    if unsafe { WaitForSingleObject(h.raw(), 0) } == WAIT_OBJECT_0 {
        return Probe::Gone;
    }
    Probe::Live(image(&h))
}

/// Image file name (e.g. `epmd.exe`) of a process, and whether the image is the system
/// console host (`%SystemRoot%\System32\conhost.exe`), if it can be queried.
fn image(h: &Handle) -> Option<(String, bool)> {
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: valid handle; buffer and length describe `buf`.
    let ok = unsafe {
        QueryFullProcessImageNameW(h.raw(), PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len)
    };
    if ok == 0 {
        return None;
    }
    let path = &buf[..len as usize];
    let start = path
        .iter()
        .rposition(|&c| c == b'\\' as u16 || c == b'/' as u16)
        .map_or(0, |i| i + 1);
    let name = OsString::from_wide(&path[start..])
        .to_string_lossy()
        .into_owned();
    Some((name, is_console_host(path)))
}

/// Executable names of every live process on the machine (a Toolhelp snapshot).
pub(crate) fn process_names() -> io::Result<Vec<String>> {
    // SAFETY: plain call.
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let snap = Handle(snap);
    // SAFETY: zeroed is valid for PROCESSENTRY32W; dwSize set as required.
    let mut pe: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    pe.dwSize = size_of::<PROCESSENTRY32W>() as u32;
    let mut out = Vec::new();
    // SAFETY: valid snapshot handle and entry pointer.
    let mut more = unsafe { Process32FirstW(snap.raw(), &mut pe) } != 0;
    while more {
        let len = pe.szExeFile.iter().position(|&c| c == 0).unwrap_or(260);
        out.push(
            OsString::from_wide(&pe.szExeFile[..len])
                .to_string_lossy()
                .into_owned(),
        );
        // SAFETY: as above.
        more = unsafe { Process32NextW(snap.raw(), &mut pe) } != 0;
    }
    Ok(out)
}

/// Fallback for members whose image could not be queried: the executable name from a
/// Toolhelp process snapshot (no handle to the process needed). Without a full path the
/// console host is recognized by file name alone.
fn name_from_snapshot(members: &mut [Member]) {
    // SAFETY: plain call.
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
        return;
    }
    let snap = Handle(snap);
    // SAFETY: zeroed is valid for PROCESSENTRY32W; dwSize set as required.
    let mut pe: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    pe.dwSize = size_of::<PROCESSENTRY32W>() as u32;
    // SAFETY: valid snapshot handle and entry pointer.
    let mut more = unsafe { Process32FirstW(snap.raw(), &mut pe) } != 0;
    while more {
        if let Some(m) = members
            .iter_mut()
            .find(|m| m.pid == pe.th32ProcessID && m.name.is_empty())
        {
            let len = pe.szExeFile.iter().position(|&c| c == 0).unwrap_or(260);
            m.name = OsString::from_wide(&pe.szExeFile[..len])
                .to_string_lossy()
                .into_owned();
            m.never_owned = is_never_owned(&m.name);
            m.console_host = m.name.eq_ignore_ascii_case("conhost.exe");
        }
        // SAFETY: as above.
        more = unsafe { Process32NextW(snap.raw(), &mut pe) } != 0;
    }
}

/// True if `path` is the system console host. Compared by full path (ASCII case-insensitive,
/// as NTFS names are), so a user program that happens to be called `conhost.exe` still
/// counts as owned.
fn is_console_host(path: &[u16]) -> bool {
    static CONHOST: OnceLock<Vec<u16>> = OnceLock::new();
    let conhost = CONHOST.get_or_init(|| {
        cmdline::system_file("conhost.exe")
            .map(|p| p.as_os_str().encode_wide().collect())
            .unwrap_or_default()
    });
    !conhost.is_empty()
        && conhost.len() == path.len()
        && conhost
            .iter()
            .zip(path)
            .all(|(&a, &b)| ascii_lower(a) == ascii_lower(b))
}

fn ascii_lower(c: u16) -> u16 {
    if (u16::from(b'A')..=u16::from(b'Z')).contains(&c) {
        c + 32
    } else {
        c
    }
}

/// Posts WM_CLOSE to every visible top-level window owned by an owned member. Returns true
/// if any was posted.
fn close_windows(members: &[Member]) -> bool {
    struct Ctx {
        pids: Vec<u32>,
        posted: bool,
    }
    unsafe extern "system" fn each(hwnd: HWND, lparam: LPARAM) -> i32 {
        // SAFETY: `lparam` is the `Ctx` passed to EnumWindows below, alive for the call.
        let ctx = unsafe { &mut *(lparam as *mut Ctx) };
        let mut pid = 0u32;
        // SAFETY: valid window handle from EnumWindows.
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        // SAFETY: as above.
        if ctx.pids.binary_search(&pid).is_ok() && unsafe { IsWindowVisible(hwnd) } != 0 {
            // SAFETY: as above.
            ctx.posted |= unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) } != 0;
        }
        1
    }
    let mut pids: Vec<u32> = members
        .iter()
        .filter(|m| m.owned())
        .map(|m| m.pid)
        .collect();
    pids.sort_unstable();
    let mut ctx = Ctx {
        pids,
        posted: false,
    };
    // SAFETY: the callback only touches `ctx` through `lparam` during this call.
    unsafe { EnumWindows(Some(each), &mut ctx as *mut Ctx as LPARAM) };
    ctx.posted
}

/// True if the IDE has a console that children can share.
fn has_console() -> bool {
    // SAFETY: plain call.
    !unsafe { GetConsoleWindow() }.is_null()
}

/// Resumes the (single) thread of a process created with CREATE_SUSPENDED.
fn resume_process(pid: u32) -> io::Result<()> {
    // SAFETY: plain call.
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    if snap == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let snap = Handle(snap);
    // SAFETY: zeroed is valid for THREADENTRY32; dwSize set as required.
    let mut te: THREADENTRY32 = unsafe { std::mem::zeroed() };
    te.dwSize = size_of::<THREADENTRY32>() as u32;
    let mut resumed = false;
    // SAFETY: valid snapshot handle and entry pointer.
    let mut more = unsafe { Thread32First(snap.raw(), &mut te) } != 0;
    while more {
        if te.th32OwnerProcessID == pid {
            // SAFETY: plain calls.
            let t = Handle::from_nullable(unsafe {
                OpenThread(THREAD_SUSPEND_RESUME, 0, te.th32ThreadID)
            })?;
            // SAFETY: valid thread handle.
            if unsafe { ResumeThread(t.raw()) } == u32::MAX {
                return Err(io::Error::last_os_error());
            }
            resumed = true;
        }
        // SAFETY: as above.
        more = unsafe { Thread32Next(snap.raw(), &mut te) } != 0;
    }
    if resumed {
        Ok(())
    } else {
        Err(io::Error::other(
            "suspended process has no thread to resume",
        ))
    }
}

fn assign(job: &Handle, process: HANDLE) -> io::Result<()> {
    // SAFETY: valid handles.
    check(unsafe { AssignProcessToJobObject(job.raw(), process) })
}

/// Spawned pipe-mode process and its standard streams.
pub(crate) struct Spawned {
    pub(crate) leader: Leader,
    pub(crate) tree: Tree,
    pub(crate) stdin: Option<ChildStdin>,
    pub(crate) stdout: Option<ChildStdout>,
    pub(crate) stderr: Option<ChildStderr>,
}

pub(crate) fn spawn_pipes(spec: &CommandSpec) -> io::Result<Spawned> {
    let job = new_job()?;
    let program = cmdline::resolve_program(spec)?;
    // std alone only finds `.exe` on PATH (not `mix.bat`), so resolve first; std still
    // handles quoting, the safe `.bat` wrapper and the environment.
    let mut cmd = spec.to_std_program(program.as_os_str());
    cmd.stdin(std_stdio(spec.stdin))
        .stdout(std_stdio(spec.stdout))
        .stderr(std_stdio(spec.stderr));
    let console_shared = has_console();
    let mut flags = CREATE_SUSPENDED | CREATE_NEW_PROCESS_GROUP;
    if !console_shared {
        // A GUI IDE has no console; without this every console child would pop a window.
        flags |= CREATE_NO_WINDOW;
    }
    cmd.creation_flags(flags);
    let mut child = cmd.spawn()?;
    let setup =
        assign(&job, child.as_raw_handle() as HANDLE).and_then(|()| resume_process(child.id()));
    if let Err(e) = setup {
        let _ = child.kill();
        let _ = child.wait();
        return Err(e);
    }
    let pid = child.id();
    Ok(Spawned {
        stdin: child.stdin.take(),
        stdout: child.stdout.take(),
        stderr: child.stderr.take(),
        leader: Leader::Std(child),
        tree: Tree {
            job,
            leader: pid,
            pty: None,
            console_shared,
        },
    })
}

pub(crate) fn spawn_pty(
    spec: &CommandSpec,
    size: PtySize,
) -> io::Result<(Leader, Tree, PtyMaster)> {
    let job = new_job()?;
    let (con, master) = pty::PseudoConsole::open(size)?;
    let (process, pid) = pty::create_process(spec, &con, |h| assign(&job, h))?;
    Ok((
        Leader::Raw { process, pid },
        // Not CREATE_NEW_PROCESS_GROUP: that would disable Ctrl+C in the session. Console
        // events reach the tree through the pseudoconsole instead.
        Tree {
            job,
            leader: pid,
            pty: Some(con),
            console_shared: false,
        },
        master,
    ))
}

pub(crate) fn pty_resize(_master: &PtyMaster, tree: &Tree, size: PtySize) -> io::Result<()> {
    match &tree.pty {
        Some(con) => con.resize(size),
        None => Err(io::Error::new(
            io::ErrorKind::NotConnected,
            "pseudoconsole already closed",
        )),
    }
}

/// See [`crate::PtyProcess::runs_a_command`].
pub(crate) fn pty_runs_a_command(
    _master: &PtyMaster,
    tree: &Tree,
    root: u32,
    _program: &std::ffi::OsStr,
) -> io::Result<bool> {
    Ok(tree
        .members()?
        .iter()
        .any(|m| m.pid != root && !m.console_host && !m.never_owned))
}

pub(crate) fn pty_close(_master: &mut PtyMaster, tree: &mut Tree) {
    if let Some(con) = tree.pty.take() {
        con.close_in_background();
    }
}

/// Handles have no per-process limit to raise on Windows.
pub(crate) fn raise_open_file_limit(_want: u64) -> Option<(u64, u64)> {
    None
}
