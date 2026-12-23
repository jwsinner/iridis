//! The macro viewer's worker: one thread that owns the scratch VM (ADR 0500).
//!
//! - **Warm.** The VM starts when the service starts (the viewer opened in a trusted
//!   folder) and stays up: an expansion after a pause costs the expansion, not a boot.
//! - **Newest wins.** Requests queue on a channel; the worker runs only the newest one, and
//!   a newer request cancels the one in flight (the helper kills its worker). The GUI sends
//!   a newer one only when the one in flight is overdue (ADR 0580), so normally it waits.
//! - **Kill switch.** The helper kills an expansion at its deadline; the worker then stops
//!   the whole VM tree through ide-proc and starts a fresh one (a killed compile can leave
//!   the VM's code server half-updated). A VM that exits is restarted on the next request,
//!   at most [`MAX_RESTARTS`] times a minute.
//! - **Trust.** The VM spawns through the project's [`TrustedProject`] token only; revoking
//!   trust stops it (ide-mix), and the service reports the VM as stopped.
//!
//! Events go to the caller's callback on the worker thread; the GUI forwards them to its
//! own thread. Nothing here is on a keystroke path.

use std::io::Read;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use ide_mix::TrustedProject;
use ide_proc::{CommandSpec, StdioMode, StopOptions, Supervisor};

use super::wire::{self, TextRef};
use super::{EXPANDER_SOURCE, ExpandRequest, INLINE_TEXT_MAX, Outcome, expander_hash};
use crate::helper::{
    CAP_SCRATCH, HelperDist, LaunchMode, RunOptions, RunState, RuntimeClient, RuntimeError,
    RuntimeRun, Stdio, method,
};

/// Restarts allowed per minute before the service gives up (until [`MacroService::restart`]).
pub const MAX_RESTARTS: usize = 3;

/// The environment variable that turns the helper's scratch methods on (read and unset by
/// the helper at boot).
pub const SCRATCH_VAR: &str = "IRIDIS_RUNTIME_SCRATCH";

/// The scratch VM's command after `mix`: no application start, no compile, no deps check.
/// The `-e` runs once Mix has loaded the project and its code paths; MACRO_PREPARE waits for
/// it (the helper attaches while Elixir itself is still booting).
pub const MIX_ARGS: [&str; 7] = [
    "run",
    "--no-start",
    "--no-compile",
    "--no-deps-check",
    "--no-halt",
    "-e",
    ":iridis_helper_scratch.loaded()",
];

/// How to start the scratch VM.
#[derive(Clone)]
pub struct ServiceConfig {
    /// Owned-process supervision.
    pub supervisor: Supervisor,
    /// The folder's trust token (nothing spawns without it).
    pub project: TrustedProject,
    /// The project root (the VM's working directory).
    pub root: PathBuf,
    /// The trusted toolchain's `mix` command, without arguments.
    pub mix: CommandSpec,
    /// The installed helper.
    pub dist: HelperDist,
    /// Where long unsaved buffers are written for the VM to read.
    pub scratch_dir: PathBuf,
    /// How long the VM may take to boot and attach.
    pub boot_timeout: Duration,
}

/// The scratch VM's state, for the panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VmState {
    /// Booting (or restarting).
    Starting,
    /// Ready: Elixir version and the boot time (spawn to prepared).
    Ready {
        /// `System.version()` in the VM.
        elixir: String,
        /// Spawn to expander compiled.
        boot: Duration,
    },
    /// Could not start; the text says why (with the VM's last output line, if any).
    Failed(String),
    /// Stopped (service stopped or trust revoked).
    Stopped,
}

/// Why a request produced no [`Outcome`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServiceError {
    /// The expansion hit its time limit; the VM was restarted.
    TimedOut(Duration),
    /// The VM is not available (see the last [`VmState`]).
    NoVm(String),
    /// The VM went away during the request; it restarts on the next one.
    VmDown(String),
    /// Anything else (helper or decode error).
    Failed(String),
}

impl std::fmt::Display for ServiceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ServiceError::TimedOut(d) => write!(
                f,
                "the expansion took longer than {} s and was stopped (does the macro loop?); the scratch VM was restarted",
                d.as_secs_f32()
            ),
            ServiceError::NoVm(m) | ServiceError::VmDown(m) | ServiceError::Failed(m) => {
                f.write_str(m)
            }
        }
    }
}

/// What the service reports.
#[derive(Debug)]
pub enum ServiceEvent {
    /// The VM's state changed.
    Vm(VmState),
    /// A request finished (the newest one only; superseded requests report nothing).
    Done {
        /// The caller's serial for the request.
        serial: u64,
        /// The answer.
        result: Result<Box<Outcome>, ServiceError>,
        /// Submit to decoded (includes waiting for the VM to boot, if it was not ready).
        latency: Duration,
        /// Time in the VM's answer (send to reply).
        vm: Duration,
    },
    /// The VM's helper client: `Some` once it is ready, `None` when it goes away. Other
    /// features (Evaluate Selection's scratch target, ADR 0647) send their own requests
    /// through it; the client is a cheap clone.
    Client(Option<RuntimeClient>),
}

enum Cmd {
    Expand {
        serial: u64,
        req: Box<ExpandRequest>,
        at: Instant,
    },
    Restart,
    Stop,
}

/// Handle to the worker. Dropping it stops the VM (on the worker thread).
pub struct MacroService {
    tx: Sender<Cmd>,
    thread: Option<JoinHandle<()>>,
}

impl MacroService {
    /// Starts the worker, which boots the VM right away.
    pub fn start(cfg: ServiceConfig, on_event: Box<dyn FnMut(ServiceEvent) + Send>) -> Self {
        let (tx, rx) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("iridis-macro".into())
            .spawn(move || Worker::new(cfg, rx, on_event).run())
            .ok();
        MacroService { tx, thread }
    }

    /// Queues an expansion (the newest queued one runs; older ones are dropped).
    pub fn expand(&self, serial: u64, req: ExpandRequest) {
        let _ = self.tx.send(Cmd::Expand {
            serial,
            req: Box::new(req),
            at: Instant::now(),
        });
    }

    /// Stops the VM and starts a fresh one (also clears the restart limit).
    pub fn restart(&self) {
        let _ = self.tx.send(Cmd::Restart);
    }

    /// Stops the worker and waits for it (tests and shutdown paths that may block).
    pub fn shutdown(mut self) {
        let _ = self.tx.send(Cmd::Stop);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for MacroService {
    fn drop(&mut self) {
        // The worker stops the VM itself; never block the dropping thread on it.
        let _ = self.tx.send(Cmd::Stop);
    }
}

struct Vm {
    run: RuntimeRun,
    client: RuntimeClient,
    output: Receiver<Vec<u8>>,
}

struct Worker {
    cfg: ServiceConfig,
    rx: Receiver<Cmd>,
    emit: Box<dyn FnMut(ServiceEvent) + Send>,
    vm: Option<Vm>,
    restarts: Vec<Instant>,
    last_failure: Option<String>,
    stop: bool,
}

impl Worker {
    fn new(
        cfg: ServiceConfig,
        rx: Receiver<Cmd>,
        emit: Box<dyn FnMut(ServiceEvent) + Send>,
    ) -> Self {
        Worker {
            cfg,
            rx,
            emit,
            vm: None,
            restarts: Vec::new(),
            last_failure: None,
            stop: false,
        }
    }

    fn run(mut self) {
        self.boot();
        while !self.stop {
            match self.rx.recv_timeout(Duration::from_millis(500)) {
                Ok(cmd) => self.handle(cmd),
                Err(RecvTimeoutError::Timeout) => self.check_alive(),
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        self.shutdown_vm();
        (self.emit)(ServiceEvent::Vm(VmState::Stopped));
    }

    fn handle(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Stop => self.stop = true,
            Cmd::Restart => {
                self.restarts.clear();
                self.last_failure = None;
                self.shutdown_vm();
                self.boot();
            }
            Cmd::Expand { serial, req, at } => {
                // Newest wins: drain what queued meanwhile.
                let (mut serial, mut req, mut at) = (serial, req, at);
                loop {
                    match self.rx.try_recv() {
                        Ok(Cmd::Expand {
                            serial: s,
                            req: r,
                            at: a,
                        }) => {
                            serial = s;
                            req = r;
                            at = a;
                        }
                        Ok(other) => {
                            self.handle(other);
                            if self.stop {
                                return;
                            }
                        }
                        Err(_) => break,
                    }
                }
                self.expand(serial, *req, at);
            }
        }
    }

    /// Notices a VM that died while idle (reported once; restarted on the next request).
    fn check_alive(&mut self) {
        let Some(vm) = &mut self.vm else {
            return;
        };
        vm.run.poll();
        drain(vm);
        if matches!(
            vm.run.state(),
            RunState::Exited(_) | RunState::Stopped { .. }
        ) {
            let why = exit_text(vm);
            self.vm = None;
            (self.emit)(ServiceEvent::Client(None));
            (self.emit)(ServiceEvent::Vm(VmState::Failed(why)));
        }
    }

    fn may_restart(&mut self) -> bool {
        let now = Instant::now();
        self.restarts
            .retain(|t| now.duration_since(*t) < Duration::from_secs(60));
        if self.restarts.len() >= MAX_RESTARTS {
            return false;
        }
        self.restarts.push(now);
        true
    }

    fn boot(&mut self) {
        if !self.cfg.project.is_valid() {
            self.last_failure = Some("the folder is no longer trusted".into());
            (self.emit)(ServiceEvent::Vm(VmState::Stopped));
            return;
        }
        (self.emit)(ServiceEvent::Vm(VmState::Starting));
        let t0 = Instant::now();
        match start_vm(&self.cfg) {
            Ok((vm, elixir)) => {
                let client = vm.client.clone();
                self.vm = Some(vm);
                self.last_failure = None;
                (self.emit)(ServiceEvent::Vm(VmState::Ready {
                    elixir,
                    boot: t0.elapsed(),
                }));
                (self.emit)(ServiceEvent::Client(Some(client)));
            }
            Err(e) => {
                self.last_failure = Some(e.clone());
                (self.emit)(ServiceEvent::Vm(VmState::Failed(e)));
            }
        }
    }

    fn shutdown_vm(&mut self) {
        if let Some(mut vm) = self.vm.take() {
            (self.emit)(ServiceEvent::Client(None));
            let _ = vm
                .run
                .stop(StopOptions::with_grace(Duration::from_millis(500)));
        }
    }

    fn ensure_vm(&mut self) -> Result<(), ServiceError> {
        if let Some(vm) = &mut self.vm {
            vm.run.poll();
            if matches!(vm.run.state(), RunState::Attached) && vm.client.is_connected() {
                return Ok(());
            }
            self.shutdown_vm();
        }
        if self.last_failure.is_some() && !self.may_restart() {
            return Err(ServiceError::NoVm(
                self.last_failure
                    .clone()
                    .unwrap_or_else(|| "the scratch VM is not running".into()),
            ));
        }
        self.boot();
        if self.vm.is_some() {
            Ok(())
        } else {
            Err(ServiceError::NoVm(
                self.last_failure
                    .clone()
                    .unwrap_or_else(|| "the scratch VM is not running".into()),
            ))
        }
    }

    fn expand(&mut self, serial: u64, req: ExpandRequest, at: Instant) {
        let mut serial = serial;
        let mut req = req;
        let mut at = at;
        'request: loop {
            if let Err(e) = self.ensure_vm() {
                self.done(serial, Err(e), at, Duration::ZERO);
                return;
            }
            let payload = match self.payload(&req) {
                Ok(p) => p,
                Err(e) => {
                    self.done(serial, Err(e), at, Duration::ZERO);
                    return;
                }
            };
            let Some(vm) = &mut self.vm else {
                return;
            };
            let sent = Instant::now();
            let mut pending = match vm
                .client
                .scratch(method::MACRO_EXPAND, &payload, req.timeout)
            {
                Ok(p) => p,
                Err(e) => {
                    let msg = e.to_string();
                    self.shutdown_vm();
                    self.done(serial, Err(ServiceError::VmDown(msg)), at, Duration::ZERO);
                    return;
                }
            };
            loop {
                // Wakes on the answer; between waits, a newer request may cancel this one.
                if let Some(r) = pending.poll_for(Duration::from_millis(2)) {
                    let vm_time = sent.elapsed();
                    let mut reboot = false;
                    let macro_text = req
                        .macro_module
                        .as_ref()
                        .and_then(|m| m.text.clone())
                        .or_else(|| {
                            req.macro_module
                                .as_ref()
                                .and_then(|m| std::fs::read_to_string(&m.path).ok().map(Into::into))
                        });
                    let result = match r {
                        Ok(tree) => wire::decode_expansion(&tree, macro_text.as_deref())
                            .map(Box::new)
                            .map_err(|e| ServiceError::Failed(e.to_string())),
                        Err(RuntimeError::Timeout(_)) => {
                            // The kill switch fired: this VM goes now, and a fresh one boots
                            // once the request is answered (below).
                            self.shutdown_vm();
                            reboot = true;
                            Err(ServiceError::TimedOut(req.timeout))
                        }
                        Err(RuntimeError::TargetDown(r)) => {
                            self.vm = None;
                            (self.emit)(ServiceEvent::Client(None));
                            let mut m = String::from("the scratch VM stopped (");
                            let _ = std::fmt::Write::write_fmt(&mut m, format_args!("{r:?})"));
                            Err(ServiceError::VmDown(m))
                        }
                        Err(e) => Err(ServiceError::Failed(e.to_string())),
                    };
                    self.done(serial, result, at, vm_time);
                    if reboot {
                        self.boot();
                    }
                    return;
                }
                // A newer request cancels this one.
                match self.rx.try_recv() {
                    Ok(Cmd::Expand {
                        serial: s,
                        req: r,
                        at: a,
                    }) => {
                        pending.cancel();
                        serial = s;
                        req = *r;
                        at = a;
                        continue 'request;
                    }
                    Ok(Cmd::Stop) => {
                        pending.cancel();
                        self.stop = true;
                        return;
                    }
                    Ok(Cmd::Restart) => {
                        pending.cancel();
                        self.handle(Cmd::Restart);
                        return;
                    }
                    Err(TryRecvError::Empty) => {}
                    Err(TryRecvError::Disconnected) => {
                        pending.cancel();
                        self.stop = true;
                        return;
                    }
                }
                if let Some(vm) = &mut self.vm {
                    drain(vm);
                }
            }
        }
    }

    fn payload(&self, req: &ExpandRequest) -> Result<Vec<u8>, ServiceError> {
        let caller = match &req.caller {
            super::Caller::At { source, .. } => Some(source),
            super::Caller::Typed { .. } => None,
        };
        let caller_file = caller
            .and_then(|s| self.spill(s, 0).transpose())
            .transpose()?;
        let macro_file = req
            .macro_module
            .as_ref()
            .and_then(|s| self.spill(s, 1).transpose())
            .transpose()?;
        let caller_ref = text_ref(
            caller.and_then(|s| s.text.as_deref()),
            caller_file.as_deref(),
        );
        let macro_ref = text_ref(
            req.macro_module.as_ref().and_then(|s| s.text.as_deref()),
            macro_file.as_deref(),
        );
        Ok(wire::encode_expand(req, &caller_ref, &macro_ref))
    }

    /// Writes a long unsaved buffer to the scratch directory; `None` for inline or disk text.
    fn spill(&self, s: &super::Source, slot: u8) -> Result<Option<PathBuf>, ServiceError> {
        let Some(text) = &s.text else {
            return Ok(None);
        };
        if text.len() <= INLINE_TEXT_MAX {
            return Ok(None);
        }
        let mut name = String::from("buffer-");
        name.push(char::from(b'0' + slot));
        name.push_str(".ex");
        let path = self.cfg.scratch_dir.join(name);
        std::fs::create_dir_all(&self.cfg.scratch_dir)
            .and_then(|_| std::fs::write(&path, text.as_bytes()))
            .map_err(|e| ServiceError::Failed(e.to_string()))?;
        Ok(Some(path))
    }

    fn done(
        &mut self,
        serial: u64,
        result: Result<Box<Outcome>, ServiceError>,
        at: Instant,
        vm: Duration,
    ) {
        (self.emit)(ServiceEvent::Done {
            serial,
            result,
            latency: at.elapsed(),
            vm,
        });
    }
}

fn text_ref<'a>(inline: Option<&'a str>, file: Option<&'a std::path::Path>) -> TextRef<'a> {
    match (file, inline) {
        (Some(f), _) => TextRef::File(f),
        (None, Some(t)) => TextRef::Inline(t),
        (None, None) => TextRef::Disk,
    }
}

/// Keeps the VM's output flowing (and the helper's diagnostic line).
fn drain(vm: &mut Vm) {
    while let Ok(chunk) = vm.output.try_recv() {
        vm.run.note_output(&chunk);
    }
}

fn exit_text(vm: &mut Vm) -> String {
    drain(vm);
    let mut m = String::from("the scratch VM exited");
    if let Some(d) = vm.run.helper_diagnostic() {
        m.push_str(": ");
        m.push_str(d);
    }
    m
}

/// Spawns the VM, waits for the helper, compiles the expander. Returns the VM and the
/// Elixir version.
fn start_vm(cfg: &ServiceConfig) -> Result<(Vm, String), String> {
    let spec = cfg
        .mix
        .clone()
        .args(MIX_ARGS)
        .env(SCRATCH_VAR, "1")
        .stdin(StdioMode::Null)
        .stdout(StdioMode::Piped)
        .stderr(StdioMode::Piped);
    let opts = RunOptions {
        mode: LaunchMode::Instrumented,
        stdio: Stdio::Pipes,
        attach_timeout: cfg.boot_timeout,
    };
    let mut run = RuntimeRun::start(
        &cfg.supervisor,
        &cfg.project,
        &cfg.root,
        spec,
        &cfg.dist,
        opts,
    )
    .map_err(|e| {
        let mut m = String::from("could not start the scratch VM: ");
        let _ = std::fmt::Write::write_fmt(&mut m, format_args!("{e}"));
        m
    })?;
    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    let p = run.process_mut();
    let outs: [Option<Box<dyn Read + Send>>; 2] = [
        p.take_stdout().map(|r| Box::new(r) as Box<dyn Read + Send>),
        p.take_stderr().map(|r| Box::new(r) as Box<dyn Read + Send>),
    ];
    // The last lines of output, for a VM that fails to boot.
    let mut tail: Vec<u8> = Vec::new();
    for r in outs.into_iter().flatten() {
        let tx = tx.clone();
        let _ = std::thread::Builder::new()
            .name("iridis-macro-out".into())
            .spawn(move || pump(r, tx));
    }
    drop(tx);
    let deadline = Instant::now() + cfg.boot_timeout;
    while *run.state() == RunState::Starting && Instant::now() < deadline {
        while let Ok(chunk) = rx.try_recv() {
            run.note_output(&chunk);
            keep_tail(&mut tail, &chunk);
        }
        if !run.poll() {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    let fail = |run: &mut RuntimeRun, tail: &[u8], why: &str| -> String {
        let _ = run.stop(StopOptions::with_grace(Duration::from_millis(300)));
        let mut m = String::from(why);
        let last = String::from_utf8_lossy(tail);
        let last = last.trim();
        if !last.is_empty() {
            m.push_str(": ");
            m.push_str(last.lines().last().unwrap_or(last));
        }
        m
    };
    match run.state() {
        RunState::Attached => {}
        RunState::Starting => {
            return Err(fail(
                &mut run,
                &tail,
                "the scratch VM did not start in time",
            ));
        }
        _ => {
            while let Ok(chunk) = rx.recv_timeout(Duration::from_millis(100)) {
                keep_tail(&mut tail, &chunk);
            }
            return Err(fail(&mut run, &tail, "the scratch VM did not start"));
        }
    }
    let Some(client) = run.client() else {
        return Err(fail(&mut run, &tail, "the scratch VM did not attach"));
    };
    if client.capabilities() & CAP_SCRATCH == 0 {
        return Err(fail(
            &mut run,
            &tail,
            "the runtime helper did not enable its scratch methods",
        ));
    }
    let prepare = wire::encode_prepare(EXPANDER_SOURCE, expander_hash());
    let answer = client
        .scratch(method::MACRO_PREPARE, &prepare, Duration::from_secs(60))
        .and_then(|p| p.wait());
    let elixir = match answer {
        Ok(t) => t
            .map_get(t.root(), "elixir")
            .and_then(|n| t.as_binary(n))
            .map(|b| String::from_utf8_lossy(b).into_owned())
            .unwrap_or_default(),
        Err(e) => {
            // The VM's last words say why (a Mix error while loading the project, say).
            let until = Instant::now() + Duration::from_millis(300);
            while let Ok(chunk) = rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
                keep_tail(&mut tail, &chunk);
            }
            run.poll();
            let m = if matches!(run.state(), RunState::Exited(_) | RunState::Stopped { .. }) {
                String::from("the scratch VM stopped while loading the project")
            } else {
                let mut m = String::from("the macro expander did not load: ");
                let _ = std::fmt::Write::write_fmt(&mut m, format_args!("{e}"));
                m
            };
            return Err(fail(&mut run, &tail, &m));
        }
    };
    Ok((
        Vm {
            run,
            client,
            output: rx,
        },
        elixir,
    ))
}

fn keep_tail(tail: &mut Vec<u8>, chunk: &[u8]) {
    tail.extend_from_slice(chunk);
    if tail.len() > 4096 {
        let cut = tail.len() - 4096;
        tail.drain(..cut);
    }
}

fn pump(mut r: Box<dyn Read + Send>, tx: Sender<Vec<u8>>) {
    let mut buf = vec![0u8; 8192];
    loop {
        match r.read(&mut buf) {
            Ok(0) | Err(_) => return,
            Ok(n) => {
                // The receiver may be gone (VM stopped): keep reading so the pipe drains.
                let _ = tx.send(buf[..n].to_vec());
            }
        }
    }
}
