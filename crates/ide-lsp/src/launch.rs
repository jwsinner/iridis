//! Starting the server process. The session asks a [`Launch`] for byte streams; the real
//! one runs Expert through [`ide_proc::Supervisor`] (ADR 0011: never `std::process`, so
//! the audit log sees it), tests use in-process pipes.

use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::path::PathBuf;

use ide_mix::TrustedProject;
use ide_proc::{CommandSpec, OwnedProcess, StdioMode, Supervisor};

use crate::provision::{self, ExpertBinary, ProvisionOptions};
use crate::types::{Event, Failure, Status};

/// Streams of a started server.
pub(crate) struct Launched {
    pub stdin: Box<dyn Write + Send>,
    pub stdout: Box<dyn Read + Send>,
    pub stderr: Option<Box<dyn Read + Send>>,
    /// The owned process tree, if a real process (stopped and reaped by the session).
    pub process: Option<OwnedProcess>,
}

/// Something that can start the server, possibly after provisioning it.
pub(crate) trait Launch: Send + 'static {
    /// Called before each start until it succeeds once. May block (download); emits
    /// [`Status::Provisioning`] and [`Event::Download`] through `emit`, which returns
    /// `false` when the session is being stopped (cancel).
    fn prepare(&mut self, emit: &mut dyn FnMut(Event) -> bool) -> Result<(), Failure>;
    /// Starts one server process.
    fn launch(&mut self) -> io::Result<Launched>;
    /// Gives download consent for the next `prepare`.
    fn grant_consent(&mut self) {}
}

/// Expert, provisioned per [`ProvisionOptions`], run in the project root with the
/// project's toolchain environment.
pub(crate) struct ExpertLauncher {
    pub sup: Supervisor,
    /// The project's trust token: every (re)start goes through it, so a revoked project's
    /// Expert is never restarted and revocation lists the running one (ADR 0131).
    pub trust: TrustedProject,
    pub provision: ProvisionOptions,
    pub binary: Option<ExpertBinary>,
    pub root: PathBuf,
    /// [`ide_mix::Toolchain::env`]: `PATH` with the resolved toolchain first, plus the
    /// version manager's variables.
    pub env: Vec<(OsString, OsString)>,
}

impl Launch for ExpertLauncher {
    fn prepare(&mut self, emit: &mut dyn FnMut(Event) -> bool) -> Result<(), Failure> {
        if self.binary.is_some() {
            return Ok(());
        }
        let found = provision::locate(&self.provision).map_err(Failure::Provision)?;
        let bin = match found {
            Some(b) => b,
            None => {
                if self.provision.consent == provision::DownloadConsent::Given {
                    emit(Event::Status(Status::Provisioning));
                }
                provision::provision(&self.provision, &mut |p| {
                    emit(Event::Download {
                        received: p.received,
                        total: p.total,
                    })
                })
                .map_err(Failure::Provision)?
            }
        };
        self.binary = Some(bin);
        Ok(())
    }

    fn launch(&mut self) -> io::Result<Launched> {
        let bin = self
            .binary
            .as_ref()
            .ok_or_else(|| io::Error::other("Expert is not provisioned"))?;
        let mut spec = CommandSpec::new(&bin.path)
            .arg("--stdio")
            .cwd(&self.root)
            .stdin(StdioMode::Piped)
            .stdout(StdioMode::Piped)
            .stderr(StdioMode::Piped);
        for (k, v) in &self.env {
            spec = spec.env(k, v);
        }
        // Without SHELL, Expert takes PATH from its environment instead of starting the
        // user's interactive login shell in the project to ask for one (ADR 0082): the
        // engine then runs exactly the toolchain the doctor resolved, and no shell rc files
        // run (or slow the start).
        if cfg!(unix) {
            spec = spec.env_remove("SHELL");
        }
        let mut p = self.trust.spawn(&self.sup, &spec)?;
        let stdin = p
            .take_stdin()
            .ok_or_else(|| io::Error::other("no stdin pipe"))?;
        let stdout = p
            .take_stdout()
            .ok_or_else(|| io::Error::other("no stdout pipe"))?;
        let stderr = p.take_stderr();
        Ok(Launched {
            stdin: Box::new(stdin),
            stdout: Box::new(stdout),
            stderr: stderr.map(|s| Box::new(s) as Box<dyn Read + Send>),
            process: Some(p),
        })
    }

    fn grant_consent(&mut self) {
        self.provision.consent = provision::DownloadConsent::Given;
    }
}
