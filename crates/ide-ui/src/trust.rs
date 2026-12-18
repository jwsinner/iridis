//! The IDE's trust store (spec §9.2, G9; ADRs 0130, 0131, 0135, 0190).
//!
//! **Invariant: the GUI spawns nothing for a project until it holds a
//! [`TrustedProject`] for it, and only [`TrustStore`] issues those.** Everything that runs
//! project code (toolchain resolution beyond static files, the project probe, Expert, the
//! ExUnit formatter, test runs, the runtime helper) takes the token; an untrusted folder
//! gets the static, files-only answers.
//!
//! One store per process, opened in `main()` before the UI (one small file read, well under
//! a millisecond) so a trusted project's toolchain work can start during UI init.
//!
//! Perf runs (`cargo xtask perf-e2e`) have no one to click "Trust folder": with
//! [`ENV_TRUST_FOR_PERF`] the store is a throwaway file in the temp directory (never the
//! user's), and the startup folder is trusted in it through [`Store::trust`], the same call
//! the banner's button makes. Logged as a warning and shown in About.

use std::path::{Path, PathBuf};

use ide_mix::TrustedProject;
use ide_mix::trust::{TrustError, TrustStore};

/// **Perf-harness-only switch.** `IRIDIS_TRUST_FOR_PERF=1` trusts the startup folder in a
/// throwaway store (see the module docs) so `cargo xtask perf-e2e` can measure `ttw.s3` and
/// `ttw.s4`: the IDE then runs the project's toolchain, downloads the pinned Expert if it is
/// missing (SHA-256 verified) and starts it. Never set by default and not a user setting.
pub const ENV_TRUST_FOR_PERF: &str = "IRIDIS_TRUST_FOR_PERF";

/// Whether the perf-harness trust switch is on.
pub fn trusted_for_perf() -> bool {
    std::env::var(ENV_TRUST_FOR_PERF).is_ok_and(|v| v.trim() == "1")
}

/// Where the store lives: `trust.json` in the app-data directory (`IRIDIS_DATA_DIR` when
/// set, which isolates profiles and perf runs; otherwise the same directory as
/// `ide_mix::trust::default_store_path`).
pub fn store_path() -> Option<PathBuf> {
    crate::paths::data_dir().map(|d| d.join("trust.json"))
}

/// The process's trust store and what went wrong opening it.
pub struct Store {
    store: TrustStore,
    /// The store file could not be read (damaged, or written by a newer Iridis): every
    /// folder is untrusted and nothing is written until the user resets it.
    problem: Option<String>,
    /// The unreadable store file, left untouched (Reset moves it aside).
    damaged: Option<PathBuf>,
    /// The perf switch made this store (About shows it).
    perf: bool,
}

impl Store {
    /// Opens the user's store; with [`ENV_TRUST_FOR_PERF`], a throwaway store with
    /// `startup_root` trusted instead.
    pub fn open(startup_root: Option<&Path>) -> Store {
        if trusted_for_perf() {
            return Self::open_for_perf(startup_root);
        }
        match store_path() {
            Some(file) => Self::open_file(file),
            None => Store {
                store: TrustStore::in_memory(),
                problem: Some(
                    "no app-data directory (HOME or LOCALAPPDATA is not set): trust is not \
                     remembered"
                        .to_owned(),
                ),
                damaged: None,
                perf: false,
            },
        }
    }

    /// Opens the store at `file` (missing = empty). A damaged or newer file is left alone.
    pub fn open_file(file: PathBuf) -> Store {
        match TrustStore::open(&file) {
            Ok(store) => Store {
                store,
                problem: None,
                damaged: None,
                perf: false,
            },
            Err(e) => {
                log::warn!("trust store {}: {e}", file.display());
                Store {
                    store: TrustStore::in_memory(),
                    problem: Some(describe_open_error(&e)),
                    damaged: Some(file),
                    perf: false,
                }
            }
        }
    }

    fn open_for_perf(startup_root: Option<&Path>) -> Store {
        let file =
            std::env::temp_dir().join(format!("iridis-perf-trust-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let mut s = Self::open_file(file);
        s.perf = true;
        if let Some(root) = startup_root {
            log::warn!(
                "{ENV_TRUST_FOR_PERF}=1: trusting {} in a throwaway store for a perf run; its \
                 toolchain and Expert will run",
                root.display()
            );
            if let Err(e) = s.trust(root) {
                log::warn!("perf trust failed, the project stays untrusted: {e}");
            }
        }
        s
    }

    /// The token for `root` if it (or a folder above it) is trusted.
    pub fn get(&self, root: &Path) -> Option<TrustedProject> {
        self.store.get(root)
    }

    /// Trusts `root` and remembers it. Refused while the store file is unreadable (the
    /// user's other grants would be lost on the next write).
    pub fn trust(&mut self, root: &Path) -> Result<TrustedProject, String> {
        if self.damaged.is_some()
            && let Some(p) = &self.problem
        {
            return Err(p.clone());
        }
        self.store.trust(root, None).map_err(|e| e.to_string())
    }

    /// Why trust is not remembered, if it is not.
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// True if the perf switch made this store.
    pub fn is_perf(&self) -> bool {
        self.perf
    }
}

fn describe_open_error(e: &TrustError) -> String {
    match e {
        TrustError::Corrupt { .. } => "Iridis's list of trusted folders is damaged; every folder \
                                       is untrusted until you trust it again"
            .to_owned(),
        TrustError::NewerSchema { .. } => "the list of trusted folders was written by a newer \
                                           Iridis; every folder is untrusted in this version"
            .to_owned(),
        e => format!(
            "the list of trusted folders could not be read ({e}); every folder is \
                      untrusted"
        ),
    }
}
