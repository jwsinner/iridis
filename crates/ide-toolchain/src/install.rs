//! Installing a [`Selection`]: plan, download, verify, extract, configure, commit, check,
//! and roll back on any failure or cancel (ADRs 0380, 0382).
//!
//! # Steps
//!
//! 1. Lock `<root>/tmp/.iridis-install.lock` (an OS file lock: two IDE windows never
//!    install at once; a crashed IDE releases it). Remove leftovers of earlier interrupted
//!    Iridis installs (`*.part`, `*.staging`, installs whose marker says `staged`).
//! 2. For each archive not installed yet: get the expected SHA-256 (pinned, else the
//!    publisher's list), then stream the download into `tmp/<file>.<pid>.part` while
//!    hashing. A mismatch deletes the file and stops.
//! 3. Extract into `tmp/<name>.<pid>.staging` and delete the archive.
//! 4. Configure: on Linux, OTP's own `Install -cross -sasl <final dir>` run inside the
//!    staging directory (`-cross` writes the final path into `bin/erl` while working in
//!    the current directory, so the tree can be moved into place afterwards).
//! 5. Commit: write the marker (`staged`), rename each staging directory to its final
//!    place (same file system, atomic per directory).
//! 6. Check: `erl` starts `crypto`, `elixir` prints its version, with the new bin
//!    directories first on `PATH`. Then the markers say `complete`.
//!
//! Any error or cancel before the markers say `complete` removes everything this run
//! created (part files, staging directories and committed directories). Directories that
//! existed before the run are never touched. Nothing is put on any `PATH` by installing:
//! resolution picks the install up afterwards (see [`crate::resolve`]).

use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ide_proc::{CommandSpec, ExitInfo, StdioMode, StopOptions, Supervisor};
use sha2::{Digest, Sha256};

use ide_mix::HostEnv;

use crate::catalog::{self, Artifact, ChecksumSource, Tool};
use crate::extract::{self, ExtractError};
use crate::layout::{self, Installs, Layout, Marker, MarkerState, VerifiedBy};
use crate::net::{self, FetchError, Fetcher};
use crate::platform::Platform;
use crate::select::Selection;

/// A cancel flag shared with the UI.
#[derive(Clone, Debug, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    /// A fresh, unset flag.
    pub fn new() -> Self {
        Self::default()
    }
    /// Requests cancellation.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
    /// True once cancelled.
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// One archive to install.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanItem {
    /// What to download.
    pub artifact: Artifact,
    /// Final install directory.
    pub dest: PathBuf,
    /// True if `dest` is already installed (reused, not downloaded).
    pub present: bool,
}

/// What an install would do, for the confirmation dialog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    /// The pair.
    pub selection: Selection,
    /// OTP first, then Elixir.
    pub items: Vec<PlanItem>,
    /// The install root.
    pub root: PathBuf,
}

impl Plan {
    /// The final OTP directory.
    pub fn otp_dir(&self) -> &Path {
        &self.items[0].dest
    }

    /// The final Elixir directory.
    pub fn elixir_dir(&self) -> &Path {
        &self.items[1].dest
    }

    /// True if nothing needs downloading.
    pub fn is_noop(&self) -> bool {
        self.items.iter().all(|i| i.present)
    }

    /// Lines for the confirmation dialog: what is downloaded from where and where it goes.
    pub fn describe(&self) -> Vec<String> {
        self.items
            .iter()
            .map(|i| {
                let what = match i.artifact.tool {
                    Tool::Otp => format!("Erlang/OTP {}", i.artifact.version),
                    Tool::Elixir => format!(
                        "Elixir {} (OTP {} build)",
                        i.artifact.version,
                        i.artifact.elixir_otp.unwrap_or(0)
                    ),
                };
                if i.present {
                    format!("{what}: already installed in {}", i.dest.display())
                } else {
                    format!(
                        "{what}: {} → {} ({})",
                        i.artifact.url,
                        i.dest.display(),
                        if i.artifact.pinned_sha256.is_some() {
                            "SHA-256 pinned in Iridis"
                        } else {
                            "SHA-256 from the publisher's list"
                        }
                    )
                }
            })
            .collect()
    }
}

/// Plans installing `sel` (pure apart from the `installs` already discovered).
pub fn plan(sel: &Selection, platform: &Platform, layout: &Layout, installs: &Installs) -> Plan {
    // Linux: the newest Ubuntu build line this glibc loads that has a pinned archive for the
    // version, else the newest line (its list is consulted when installing).
    let ubuntu = match platform {
        Platform::Linux { builds, .. } => builds
            .iter()
            .find(|b| {
                catalog::otp_artifact(platform, &sel.otp, Some(b.release))
                    .pinned_sha256
                    .is_some()
            })
            .map(|b| b.release),
        _ => None,
    };
    let otp = catalog::otp_artifact(platform, &sel.otp, ubuntu);
    let ex = catalog::elixir_artifact(&sel.elixir, sel.elixir_otp);
    let otp_dest = layout.otp_dir(&sel.otp);
    let ex_dest = layout.elixir_dir(&sel.elixir, sel.elixir_otp);
    Plan {
        selection: sel.clone(),
        items: vec![
            PlanItem {
                present: installs.otp(&sel.otp).is_some(),
                artifact: otp,
                dest: otp_dest,
            },
            PlanItem {
                present: installs.elixir(&sel.elixir, sel.elixir_otp).is_some(),
                artifact: ex,
                dest: ex_dest,
            },
        ],
        root: layout.root.clone(),
    }
}

/// Which step is running.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Waiting for another install, cleaning leftovers.
    Preparing,
    /// Reading the expected checksum.
    Checksum,
    /// Downloading (`done`/`total` bytes).
    Download,
    /// Extracting (`done` entries).
    Extract,
    /// Running OTP's `Install` script.
    Configure,
    /// Moving into place.
    Commit,
    /// Running the new toolchain once.
    Check,
    /// Installing Hex and Rebar with Mix.
    Hex,
}

impl Step {
    /// User-facing verb.
    pub fn label(self) -> &'static str {
        match self {
            Self::Preparing => "Preparing",
            Self::Checksum => "Reading checksum",
            Self::Download => "Downloading",
            Self::Extract => "Extracting",
            Self::Configure => "Configuring",
            Self::Commit => "Installing",
            Self::Check => "Checking",
            Self::Hex => "Installing Hex",
        }
    }
}

/// A progress report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    /// The tool the step works on (`None` for whole-install steps).
    pub tool: Option<Tool>,
    /// The step.
    pub step: Step,
    /// Bytes or entries done.
    pub done: u64,
    /// Total, when known.
    pub total: Option<u64>,
}

/// Why an install failed. `Display` is user-facing and names the way out. Whatever the
/// error, nothing this run created is left behind.
#[derive(Debug)]
pub enum InstallError {
    /// Another Iridis window is installing.
    Busy,
    /// The user cancelled.
    Cancelled,
    /// A download failed.
    Network(FetchError),
    /// No published checksum could be found: the archive is not installed unverified.
    NoChecksum {
        /// Archive.
        url: String,
        /// Where the checksum was looked for.
        source: String,
    },
    /// The archive does not match its checksum.
    ChecksumMismatch {
        /// Archive.
        url: String,
        /// Expected digest.
        expected: String,
        /// Actual digest.
        actual: String,
    },
    /// The archive could not be extracted.
    Extract {
        /// Archive.
        url: String,
        /// Why.
        message: String,
    },
    /// OTP's `Install` script failed.
    Configure {
        /// Its output (tail).
        output: String,
    },
    /// The installed toolchain did not run.
    Check {
        /// Which tool.
        tool: Tool,
        /// Output (tail).
        output: String,
        /// Advice (missing system libraries).
        hints: Vec<String>,
    },
    /// File-system error.
    Io {
        /// Path.
        path: PathBuf,
        /// Error.
        error: io::Error,
    },
}

impl std::fmt::Display for InstallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Busy => f.write_str(
                "Another Iridis window is installing a toolchain. Wait for it to finish.",
            ),
            Self::Cancelled => f.write_str("Install cancelled. Nothing was installed."),
            Self::Network(e) => write!(
                f,
                "Download failed ({e}). Nothing was installed; check the connection or proxy \
                 (HTTPS_PROXY) and try again."
            ),
            Self::NoChecksum { url, source } => write!(
                f,
                "No published SHA-256 was found for {url} (looked in {source}), so it was not \
                 installed. Choose another version."
            ),
            Self::ChecksumMismatch {
                url,
                expected,
                actual,
            } => write!(
                f,
                "The download from {url} is corrupt or was tampered with (SHA-256 {actual}, \
                 expected {expected}). Nothing was installed; try again."
            ),
            Self::Extract { url, message } => {
                write!(
                    f,
                    "Could not unpack {url}: {message}. Nothing was installed."
                )
            }
            Self::Configure { output } => write!(
                f,
                "Erlang/OTP's Install step failed; nothing was installed.\n{output}"
            ),
            Self::Check {
                tool,
                output,
                hints,
            } => {
                write!(f, "The new {tool} did not start, so it was removed again.")?;
                for h in hints {
                    write!(f, "\n{h}")?;
                }
                if !output.is_empty() {
                    write!(f, "\n{output}")?;
                }
                Ok(())
            }
            Self::Io { path, error } => write!(
                f,
                "Could not write {}: {error}. Nothing was installed.",
                path.display()
            ),
        }
    }
}

impl std::error::Error for InstallError {}

fn io_err(path: &Path) -> impl FnOnce(io::Error) -> InstallError + '_ {
    move |error| InstallError::Io {
        path: path.to_owned(),
        error,
    }
}

/// What an install did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    /// The OTP directory.
    pub otp_dir: PathBuf,
    /// The Elixir directory.
    pub elixir_dir: PathBuf,
    /// Directories installed by this run, with how each archive was verified.
    pub installed: Vec<(Tool, PathBuf, VerifiedBy)>,
    /// Directories that were already there and reused.
    pub reused: Vec<PathBuf>,
    /// Bytes downloaded.
    pub downloaded: u64,
    /// Wall time per step (`download otp`, `extract elixir`, …).
    pub timings: Vec<(String, Duration)>,
    /// Things to tell the user (Windows: the Visual C++ runtime is missing).
    pub notes: Vec<String>,
}

/// Runs plans.
pub struct Installer<'a> {
    /// Downloads.
    pub fetcher: &'a dyn Fetcher,
    /// Runs OTP's `Install` and the check through the IDE's audit log (ADR 0011).
    pub sup: &'a Supervisor,
    /// The platform the plan was made for (Linux build-line fallback).
    pub platform: &'a Platform,
    /// Cancel flag.
    pub cancel: Cancel,
    /// Run the post-install check (tests with fake archives turn it off).
    pub check: bool,
    /// Bound on each process (Install script, checks).
    pub timeout: Duration,
    /// After the check, install Hex and Rebar with Mix's own `mix local.hex --force` and
    /// `mix local.rebar --force` when `MIX_HOME` has none (Mix verifies Hex's signature).
    /// A failure here is reported in [`Outcome::notes`]; the toolchain stays installed.
    pub hex: bool,
    /// The environment for every process the installer starts (normally
    /// [`HostEnv::current`]); `PATH` gets the new bin directories first.
    pub env: HostEnv,
}

/// Everything this run created, removed on failure (newest first).
#[derive(Default)]
struct Created {
    files: Vec<PathBuf>,
    dirs: Vec<PathBuf>,
}

impl Created {
    fn rollback(&mut self) {
        for f in self.files.drain(..).rev() {
            let _ = fs::remove_file(&f);
        }
        for d in self.dirs.drain(..).rev() {
            let _ = fs::remove_dir_all(&d);
        }
    }
}

impl Installer<'_> {
    /// Installs `plan`. Blocking (network, disk, processes): run it off the UI thread.
    pub fn run(
        &self,
        plan: &Plan,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<Outcome, InstallError> {
        let tmp = Path::new(&plan.root).join("tmp");
        fs::create_dir_all(&tmp).map_err(io_err(&tmp))?;
        progress(Progress {
            tool: None,
            step: Step::Preparing,
            done: 0,
            total: None,
        });
        let lock_path = tmp.join(".iridis-install.lock");
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&lock_path)
            .map_err(io_err(&lock_path))?;
        // A lock released a moment ago can still be held by a process the IDE was spawning
        // at that moment (a fork shares the lock until its exec closes the descriptor), so
        // try for a little while before calling it busy.
        let deadline = Instant::now() + Duration::from_millis(250);
        loop {
            match lock.try_lock() {
                Ok(()) => break,
                Err(fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(fs::TryLockError::WouldBlock) => return Err(InstallError::Busy),
                Err(fs::TryLockError::Error(e)) => return Err(io_err(&lock_path)(e)),
            }
        }
        clean_leftovers(&Layout::new(&plan.root), &tmp);

        let mut created = Created::default();
        let r = self.run_locked(plan, &tmp, &mut created, progress);
        if r.is_err() {
            created.rollback();
        }
        drop(lock);
        r
    }

    fn cancelled(&self) -> Result<(), InstallError> {
        if self.cancel.is_cancelled() {
            Err(InstallError::Cancelled)
        } else {
            Ok(())
        }
    }

    fn run_locked(
        &self,
        plan: &Plan,
        tmp: &Path,
        created: &mut Created,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<Outcome, InstallError> {
        let pid = std::process::id();
        let mut out = Outcome {
            otp_dir: plan.otp_dir().to_owned(),
            elixir_dir: plan.elixir_dir().to_owned(),
            installed: Vec::new(),
            reused: Vec::new(),
            downloaded: 0,
            timings: Vec::new(),
            notes: Vec::new(),
        };
        // (staging dir, final dir, marker) per item to commit.
        let mut staged: Vec<(PathBuf, PathBuf, Marker, Tool)> = Vec::new();
        for item in &plan.items {
            if item.present {
                out.reused.push(item.dest.clone());
                continue;
            }
            self.cancelled()?;
            let tool = item.artifact.tool;
            let tname = tool_key(tool);
            // Checksum.
            progress(Progress {
                tool: Some(tool),
                step: Step::Checksum,
                done: 0,
                total: None,
            });
            let t0 = Instant::now();
            let (artifact, sha, verified) = self.expected(&item.artifact)?;
            out.timings
                .push((format!("checksum {tname}"), t0.elapsed()));
            self.cancelled()?;

            // Download.
            let t0 = Instant::now();
            let part = tmp.join(format!("{}.{pid}.part", artifact.file_name()));
            created.files.push(part.clone());
            let n = self.download(&artifact, &sha, &part, tool, progress)?;
            out.downloaded += n;
            out.timings
                .push((format!("download {tname}"), t0.elapsed()));

            // Extract.
            let t0 = Instant::now();
            let stage_name = format!(
                "{}.{pid}.staging",
                item.dest
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            );
            let stage = tmp.join(format!("{tname}-{stage_name}"));
            created.dirs.push(stage.clone());
            let cancel = self.cancel.clone();
            extract::extract(&part, artifact.archive, &stage, &mut |done| {
                progress(Progress {
                    tool: Some(tool),
                    step: Step::Extract,
                    done,
                    total: None,
                });
                !cancel.is_cancelled()
            })
            .map_err(|e| match e {
                ExtractError::Cancelled => InstallError::Cancelled,
                ExtractError::Bad(m) => InstallError::Extract {
                    url: artifact.url.clone(),
                    message: m,
                },
                ExtractError::Io(error) => InstallError::Io {
                    path: stage.clone(),
                    error,
                },
            })?;
            let _ = fs::remove_file(&part);
            out.timings.push((format!("extract {tname}"), t0.elapsed()));
            self.cancelled()?;

            // Configure.
            let t0 = Instant::now();
            if tool == Tool::Otp && matches!(self.platform, Platform::Linux { .. }) {
                progress(Progress {
                    tool: Some(tool),
                    step: Step::Configure,
                    done: 0,
                    total: None,
                });
                self.configure_otp(&stage, &item.dest)?;
            }
            if tool == Tool::Elixir {
                ensure_executable_bins(&stage).map_err(io_err(&stage))?;
            }
            out.timings
                .push((format!("configure {tname}"), t0.elapsed()));
            let marker = Marker {
                format: 1,
                tool: tname.to_owned(),
                version: artifact.version.clone(),
                url: artifact.url.clone(),
                sha256: sha.clone(),
                verified: verified.clone(),
                installed_at: SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs()),
                state: MarkerState::Staged,
            };
            layout::write_marker(&stage, &marker).map_err(io_err(&stage))?;
            out.installed.push((tool, item.dest.clone(), verified));
            staged.push((stage, item.dest.clone(), marker, tool));
        }
        self.cancelled()?;

        // Commit.
        let t0 = Instant::now();
        progress(Progress {
            tool: None,
            step: Step::Commit,
            done: 0,
            total: None,
        });
        for (stage, dest, _, _) in &staged {
            if let Some(p) = dest.parent() {
                fs::create_dir_all(p).map_err(io_err(p))?;
            }
            if dest.exists() {
                // Appeared while we worked (a terminal install.sh run): not ours, keep it.
                return Err(InstallError::Io {
                    path: dest.clone(),
                    error: io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        "the directory appeared while installing",
                    ),
                });
            }
            fs::rename(stage, dest).map_err(io_err(dest))?;
            created.dirs.retain(|d| d != stage);
            created.dirs.push(dest.clone());
        }
        out.timings.push(("commit".to_owned(), t0.elapsed()));

        // Check. On Windows without the Visual C++ runtime `erl` cannot start until the user
        // runs the runtime's installer (administrator rights), so the check and Hex wait for
        // that instead of rolling back a good install; the note says what to run.
        let vc_missing = matches!(self.platform, Platform::Windows) && !vcruntime_present();
        if vc_missing {
            out.notes.push(format!(
                "The Microsoft Visual C++ runtime (vcruntime140.dll) is missing, and Erlang \
                 needs it. Run {} once (it asks for administrator rights), then reopen the \
                 project; then run `mix local.hex --force` if Mix asks for Hex.",
                out.otp_dir.join("vc_redist.exe").display()
            ));
        }
        if self.check && !vc_missing {
            let t0 = Instant::now();
            progress(Progress {
                tool: None,
                step: Step::Check,
                done: 0,
                total: None,
            });
            self.check_toolchain(&out.otp_dir, &out.elixir_dir)?;
            out.timings.push(("check".to_owned(), t0.elapsed()));
        }
        if self.hex && !vc_missing && !hex_installed(&self.env) {
            let t0 = Instant::now();
            progress(Progress {
                tool: Some(Tool::Elixir),
                step: Step::Hex,
                done: 0,
                total: None,
            });
            for task in ["local.hex", "local.rebar"] {
                if let Err(e) = self.mix_task(&out.otp_dir, &out.elixir_dir, task) {
                    if matches!(e, InstallError::Cancelled) {
                        return Err(e);
                    }
                    out.notes.push(format!(
                        "`mix {task} --force` failed, so Mix cannot fetch dependencies yet; \
                         run it in a terminal later. {e}"
                    ));
                }
            }
            out.timings.push(("hex".to_owned(), t0.elapsed()));
        }
        for (_, dest, marker, _) in &staged {
            let m = Marker {
                state: MarkerState::Complete,
                ..marker.clone()
            };
            layout::write_marker(dest, &m).map_err(io_err(dest))?;
        }
        created.files.clear();
        created.dirs.clear();
        Ok(out)
    }

    /// The artifact (possibly on another Linux build line), its expected digest and how it
    /// is trusted.
    fn expected(&self, a: &Artifact) -> Result<(Artifact, String, VerifiedBy), InstallError> {
        if let Some(s) = a.pinned_sha256 {
            return Ok((a.clone(), s.to_owned(), VerifiedBy::Pinned));
        }
        let mut candidates = vec![a.clone()];
        if let (Platform::Linux { builds, .. }, Tool::Otp) = (self.platform, a.tool) {
            for b in builds {
                let alt = catalog::otp_artifact(self.platform, &a.version, Some(b.release));
                if !candidates.contains(&alt) {
                    candidates.push(alt);
                }
            }
        }
        let mut last_err = None;
        for c in candidates {
            match self.lookup(&c) {
                Ok(Some((sha, by))) => return Ok((c, sha, by)),
                Ok(None) => {}
                Err(e) => last_err = Some(e),
            }
        }
        if let Some(e) = last_err {
            return Err(InstallError::Network(e));
        }
        Err(InstallError::NoChecksum {
            url: a.url.clone(),
            source: a.checksum.url().to_owned(),
        })
    }

    fn lookup(&self, a: &Artifact) -> Result<Option<(String, VerifiedBy)>, FetchError> {
        const MAX: u64 = 4 << 20;
        Ok(match &a.checksum {
            ChecksumSource::HexBuildsTxt { url, name } => {
                let t = net::get_text(self.fetcher, url, MAX)?;
                catalog::digest_in_list(&t, name)
                    .map(|s| (s, VerifiedBy::PublisherList { url: url.clone() }))
            }
            ChecksumSource::ErlefCsv { url, name } => {
                let t = net::get_text(self.fetcher, url, MAX)?;
                catalog::digest_in_list(&t, name)
                    .map(|s| (s, VerifiedBy::PublisherList { url: url.clone() }))
            }
            ChecksumSource::GithubDigest { api_url, asset } => {
                let t = net::get_text(self.fetcher, api_url, MAX)?;
                catalog::digest_in_github_release(&t, asset).map(|s| {
                    (
                        s,
                        VerifiedBy::GithubDigest {
                            url: api_url.clone(),
                        },
                    )
                })
            }
            ChecksumSource::Sidecar { url } => {
                let t = net::get_text(self.fetcher, url, 4096)?;
                catalog::digest_in_sidecar(&t)
                    .map(|s| (s, VerifiedBy::Sidecar { url: url.clone() }))
            }
        })
    }

    fn download(
        &self,
        a: &Artifact,
        sha: &str,
        part: &Path,
        tool: Tool,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<u64, InstallError> {
        let body = self.fetcher.open(&a.url).map_err(InstallError::Network)?;
        let total = body.len;
        let mut reader = body.reader;
        let mut file = fs::File::create(part).map_err(io_err(part))?;
        let mut h = Sha256::new();
        let mut buf = vec![0u8; 256 * 1024];
        let mut done = 0u64;
        progress(Progress {
            tool: Some(tool),
            step: Step::Download,
            done,
            total,
        });
        loop {
            self.cancelled()?;
            let n = match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    return Err(InstallError::Network(FetchError {
                        url: a.url.clone(),
                        message: e.to_string(),
                    }));
                }
            };
            h.update(&buf[..n]);
            file.write_all(&buf[..n]).map_err(io_err(part))?;
            done += n as u64;
            progress(Progress {
                tool: Some(tool),
                step: Step::Download,
                done,
                total,
            });
        }
        file.sync_all().map_err(io_err(part))?;
        let actual = hex(&h.finalize());
        if actual != sha {
            return Err(InstallError::ChecksumMismatch {
                url: a.url.clone(),
                expected: sha.to_owned(),
                actual,
            });
        }
        Ok(done)
    }

    fn configure_otp(&self, stage: &Path, dest: &Path) -> Result<(), InstallError> {
        let script = stage.join("Install");
        if !script.is_file() {
            return Err(InstallError::Configure {
                output: "the archive has no Install script".to_owned(),
            });
        }
        let spec = self
            .env
            .command("/bin/sh")
            .arg(&script)
            .args(["-cross", "-sasl"])
            .arg(dest)
            .cwd(stage)
            .env("LC_ALL", "C");
        let (ok, output) = self.capture(spec)?;
        if !ok {
            return Err(InstallError::Configure {
                output: tail(&output, 20),
            });
        }
        Ok(())
    }

    fn mix_task(&self, otp: &Path, elixir: &Path, task: &str) -> Result<(), InstallError> {
        let path = check_path(&self.env, otp, elixir);
        let mix = elixir
            .join("bin")
            .join(if cfg!(windows) { "mix.bat" } else { "mix" });
        let spec = self
            .env
            .command(&mix)
            .args([task, "--force"])
            .env("PATH", &path)
            .cwd(std::env::temp_dir());
        let (ok, output) = self.capture(spec)?;
        if ok {
            Ok(())
        } else {
            Err(InstallError::Check {
                tool: Tool::Elixir,
                output: tail(&output, 10),
                hints: Vec::new(),
            })
        }
    }

    fn check_toolchain(&self, otp: &Path, elixir: &Path) -> Result<(), InstallError> {
        let path = check_path(&self.env, otp, elixir);
        let erl = layout::executable(otp, Tool::Otp);
        let spec = self
            .env
            .command(&erl)
            .args([
                "-noshell",
                "-eval",
                "ok = application:ensure_started(crypto), io:put_chars(erlang:system_info(otp_release)), halt().",
            ])
            .env("PATH", &path)
            .cwd(std::env::temp_dir());
        let (ok, output) = self.capture(spec)?;
        if !ok {
            return Err(InstallError::Check {
                tool: Tool::Otp,
                output: tail(&output, 20),
                hints: lib_hints(self.platform),
            });
        }
        let ex = layout::executable(elixir, Tool::Elixir);
        let spec = self
            .env
            .command(&ex)
            .args(["-e", "IO.puts(System.version())"])
            .env("PATH", &path)
            .cwd(std::env::temp_dir());
        let (ok, output) = self.capture(spec)?;
        if !ok {
            return Err(InstallError::Check {
                tool: Tool::Elixir,
                output: tail(&output, 20),
                hints: Vec::new(),
            });
        }
        Ok(())
    }

    /// Runs `spec` with merged output, a deadline and the cancel flag.
    fn capture(&self, spec: CommandSpec) -> Result<(bool, String), InstallError> {
        let spec = spec
            .stdin(StdioMode::Null)
            .stdout(StdioMode::Piped)
            .stderr(StdioMode::Piped);
        let mut p = self.sup.spawn(&spec).map_err(|e| InstallError::Io {
            path: PathBuf::from(spec.program()),
            error: e,
        })?;
        let read = |r: Option<Box<dyn Read + Send>>| {
            std::thread::spawn(move || {
                let mut s = Vec::new();
                if let Some(r) = r {
                    let _ = r.take(1 << 20).read_to_end(&mut s);
                }
                String::from_utf8_lossy(&s).into_owned()
            })
        };
        let out = read(p.take_stdout().map(|r| Box::new(r) as Box<dyn Read + Send>));
        let err = read(p.take_stderr().map(|r| Box::new(r) as Box<dyn Read + Send>));
        let deadline = Instant::now() + self.timeout;
        let exit = loop {
            if self.cancel.is_cancelled() {
                let _ = p.stop(StopOptions::with_grace(Duration::ZERO));
                return Err(InstallError::Cancelled);
            }
            match p.wait_timeout(Duration::from_millis(100)) {
                Ok(Some(e)) => break Some(e),
                Ok(None) if Instant::now() < deadline => {}
                _ => break None,
            }
        };
        let _ = p.stop(StopOptions::with_grace(Duration::ZERO));
        let mut text = out.join().unwrap_or_default();
        text.push_str(&err.join().unwrap_or_default());
        match exit {
            Some(e) => Ok((e == ExitInfo::Code(0), text)),
            None => Ok((false, format!("timed out after {:?}\n{text}", self.timeout))),
        }
    }
}

/// `PATH` for the check: the new bin directories, then the IDE's own.
fn check_path(env: &HostEnv, otp: &Path, elixir: &Path) -> std::ffi::OsString {
    let mut dirs = vec![elixir.join("bin"), otp.join("bin")];
    if let Some(p) = env.path() {
        dirs.extend(std::env::split_paths(p));
    }
    std::env::join_paths(dirs).unwrap_or_default()
}

fn lib_hints(platform: &Platform) -> Vec<String> {
    if !matches!(platform, Platform::Linux { .. }) {
        return Vec::new();
    }
    crate::platform::missing_linux_libs(Path::new("/"))
        .into_iter()
        .map(|(lib, pkg)| format!("{lib} was not found; install {pkg}, then try again."))
        .collect()
}

/// True if `MIX_HOME` (default `~/.mix`) has a Hex archive.
pub fn hex_installed(env: &HostEnv) -> bool {
    let mix_home = env
        .abs_path("MIX_HOME")
        .or_else(|| env.home().map(|h| h.join(".mix")));
    let Some(archives) = mix_home.map(|m| m.join("archives")) else {
        return false;
    };
    fs::read_dir(archives).is_ok_and(|rd| {
        rd.flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with("hex-"))
    })
}

#[cfg(windows)]
fn vcruntime_present() -> bool {
    let sys = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    Path::new(&sys)
        .join("System32")
        .join("vcruntime140.dll")
        .is_file()
}

#[cfg(not(windows))]
fn vcruntime_present() -> bool {
    true
}

/// Removes what earlier interrupted Iridis installs left: `tmp/*.part`, `tmp/*.staging`,
/// and install directories whose marker still says `staged`. Never touches a directory
/// without an Iridis marker.
fn clean_leftovers(layout: &Layout, tmp: &Path) {
    if let Ok(rd) = fs::read_dir(tmp) {
        for e in rd.flatten() {
            let p = e.path();
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned());
            let Some(name) = name else { continue };
            if name.ends_with(".part") {
                let _ = fs::remove_file(&p);
            } else if name.ends_with(".staging") {
                let _ = fs::remove_dir_all(&p);
            }
        }
    }
    for dir in layout.discover().incomplete {
        if layout::read_marker(&dir).is_some_and(|m| m.state == MarkerState::Staged) {
            let _ = fs::remove_dir_all(&dir);
        }
    }
}

/// Unix: the Elixir zip keeps modes, but make sure `bin/*` is executable anyway.
fn ensure_executable_bins(root: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(rd) = fs::read_dir(root.join("bin")) {
            for e in rd.flatten() {
                let p = e.path();
                if p.extension().is_none() && p.is_file() {
                    let m = fs::metadata(&p)?.permissions().mode();
                    fs::set_permissions(&p, fs::Permissions::from_mode(m | 0o755))?;
                }
            }
        }
    }
    #[cfg(not(unix))]
    let _ = root;
    Ok(())
}

fn tool_key(t: Tool) -> &'static str {
    match t {
        Tool::Otp => "otp",
        Tool::Elixir => "elixir",
    }
}

fn tail(s: &str, n: usize) -> String {
    let lines: Vec<&str> = s.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// Lowercase hex.
pub fn hex(bytes: &[u8]) -> String {
    const H: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(H[(b >> 4) as usize] as char);
        s.push(H[(b & 15) as usize] as char);
    }
    s
}

#[cfg(test)]
mod tests;
