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
//! [`ENV_TRUST_FOR_PERF`] the store is an in-memory one (never the user's file, and no
//! fsync before the toolchain starts), and the startup folder is trusted in it through
//! [`Store::trust`], the same call the banner's button makes. Logged as a warning and shown
//! in About.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use ide_mix::trust::{TrustError, TrustStore};
use ide_mix::{Revocation, TrustedProject};

/// The store as the workspace holds it: mutations (one small atomic file write with fsync)
/// run on the background executor, so the lock is held off the UI thread except for
/// lookups (a canonicalize and a scan of tens of entries).
pub type Shared = Arc<Mutex<Store>>;

/// Locks the shared store (a poisoned lock still holds a consistent store: every mutation
/// is a re-read plus one atomic write).
pub fn lock(s: &Shared) -> std::sync::MutexGuard<'_, Store> {
    s.lock().unwrap_or_else(|p| p.into_inner())
}

/// **Perf-harness-only switch.** `IRIDIS_TRUST_FOR_PERF=1` trusts the startup folder in a
/// in-memory store (see the module docs) so `cargo xtask perf-e2e` can measure `ttw.s3` and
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
    /// Opens the user's store; with [`ENV_TRUST_FOR_PERF`], an in-memory store with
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
        // In memory: a file store would fsync on `trust` before the toolchain thread starts,
        // which a user's trusted folder never does at startup (it only reads the store).
        let mut s = Store {
            store: TrustStore::in_memory(),
            problem: None,
            damaged: None,
            perf: true,
        };
        if let Some(root) = startup_root {
            log::warn!(
                "{ENV_TRUST_FOR_PERF}=1: trusting {} in an in-memory store for a perf run; its \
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

    /// The root `root`'s trust comes from, if trusted, and when it was trusted.
    pub fn record_for(&self, root: &Path) -> Option<(PathBuf, SystemTime)> {
        self.store
            .record_for(root)
            .map(|r| (r.root.clone(), r.trusted_at))
    }

    /// Every trusted root and when it was trusted, in the order they were trusted.
    pub fn records(&self) -> Vec<(PathBuf, SystemTime)> {
        self.store
            .records()
            .map(|r| (r.root.clone(), r.trusted_at))
            .collect()
    }

    /// What [`revoke`](Self::revoke) would return (for the confirmation's process count).
    pub fn preview_revoke(&self, root: &Path) -> Option<Revocation> {
        self.store.preview_revoke(root)
    }

    /// Removes the trust covering `root`; every token for it is dead when this returns.
    pub fn revoke(&mut self, root: &Path) -> Result<Option<Revocation>, String> {
        self.store.revoke(root).map_err(|e| e.to_string())
    }

    /// Re-reads the file: revocations made by another Iridis window are returned (their
    /// tokens are already dead) and roots trusted there become trusted here.
    pub fn reload(&mut self) -> Result<Vec<Revocation>, String> {
        if self.damaged.is_some() {
            return Ok(Vec::new());
        }
        self.store.reload().map_err(|e| e.to_string())
    }

    /// True if [`reset`](Self::reset) can repair the store (it is damaged, not newer).
    pub fn can_reset(&self) -> bool {
        self.damaged.is_some()
    }

    /// For a damaged store: moves the file aside (`trust.json.corrupt`) and starts empty.
    pub fn reset(&mut self) -> Result<(), String> {
        let Some(file) = self.damaged.clone() else {
            return Ok(());
        };
        let store = TrustStore::recover(&file).map_err(|e| e.to_string())?;
        self.store = store;
        self.damaged = None;
        self.problem = None;
        Ok(())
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

/// Whether a missing Expert may be downloaded without asking: only for the perf switch's
/// store (spec §9.2: downloads are explicit; the user is asked otherwise).
pub fn expert_consent(store: &Store) -> ide_lsp::DownloadConsent {
    if store.is_perf() {
        ide_lsp::DownloadConsent::Given
    } else {
        ide_lsp::DownloadConsent::NotGiven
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

/// The trust prompt (spec §9.2; wording from `crates/ide-mix/README.md` §GUI integration,
/// ADR 0135): the title, then the body as text with the byte ranges set in code type.
pub const PROMPT_TITLE: &str = "Trust this folder?";

/// The prompt's body for `root` (shown canonical, so a symlinked spelling shows its
/// target), with the ranges of the code spans (paths and file names).
pub fn prompt_body(root: &str) -> (String, Vec<std::ops::Range<usize>>) {
    let parts: &[(&str, bool)] = &[
        ("Iridis has opened ", false),
        (root, true),
        (
            " in restricted mode: you can browse, edit, search and see the provisional \
             application view, but nothing in this folder runs. Trusting lets Iridis run the \
             project\u{2019}s code: ",
            false,
        ),
        ("mix.exs", true),
        (" and the config files, formatter plugins (", false),
        (".formatter.exs", true),
        ("), version-manager configuration (", false),
        (".tool-versions", true),
        (", ", false),
        ("mise.toml", true),
        (
            ") and macros all execute code when Iridis reads the project, compiles it, starts \
             the language server, formats, or runs tests and IEx. ",
            false,
        ),
        ("Trust it only if you trust its authors.", false),
        (" Folders inside it are trusted too.", false),
    ];
    let mut text = String::new();
    let mut code = Vec::new();
    for &(t, is_code) in parts {
        let start = text.len();
        text.push_str(t);
        if is_code {
            code.push(start..text.len());
        }
    }
    (text, code)
}

/// "What is restricted mode?": the spec §9.2 trust table (capability, restricted, trusted).
pub const CAPABILITIES: [(&str, &str, &str); 5] = [
    (
        "Open, edit, save, search, syntax highlighting, outline, provisional Application \
         view, Git status",
        "Yes",
        "Yes",
    ),
    ("Read static toolchain declarations", "Yes", "Yes"),
    ("Hex search and docs browsing", "Yes", "Yes"),
    (
        "Run version managers, start Expert, format, project probe",
        "No",
        "Yes",
    ),
    (
        "Mix tasks, tests, runtime sessions, add dependency",
        "No",
        "Yes, each still an explicit action",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_names_everything_that_executes_code() {
        let (text, code) = prompt_body("/home/me/bank");
        // Spec §9.2: mix.exs, config files, formatter plugins, version-manager
        // configuration and macros can all execute code.
        for needle in [
            "mix.exs",
            "config files",
            "formatter plugins",
            "version-manager configuration",
            "macros",
            "nothing in this folder runs",
            "Folders inside it are trusted too.",
        ] {
            assert!(text.contains(needle), "{needle}");
        }
        let spans: Vec<&str> = code.iter().map(|r| &text[r.clone()]).collect();
        assert_eq!(
            spans,
            [
                "/home/me/bank",
                "mix.exs",
                ".formatter.exs",
                ".tool-versions",
                "mise.toml"
            ]
        );
    }

    #[test]
    fn trust_revoke_reload_and_damaged_store() {
        let dir = std::env::temp_dir().join(format!("iridis-ui-trust-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let root = dir.join("p");
        std::fs::create_dir_all(&root).unwrap();
        let file = dir.join("trust.json");
        let mut a = Store::open_file(file.clone());
        let token = a.trust(&root).unwrap();
        assert!(
            a.get(&root.join("lib")).is_some(),
            "folders inside are trusted"
        );
        // Another window revokes it.
        let mut b = Store::open_file(file.clone());
        assert!(b.revoke(&root).unwrap().is_some());
        assert!(token.is_valid(), "not yet seen here");
        let revs = a.reload().unwrap();
        assert_eq!(revs.len(), 1);
        assert!(!token.is_valid());
        assert!(a.get(&root).is_none());
        // A damaged file: untrusted, nothing written, reset starts empty.
        std::fs::write(&file, b"{not json").unwrap();
        let mut c = Store::open_file(file.clone());
        assert!(c.problem().is_some() && c.can_reset());
        assert!(c.trust(&root).is_err(), "no write over a damaged file");
        assert_eq!(std::fs::read(&file).unwrap(), b"{not json");
        c.reset().unwrap();
        assert!(c.problem().is_none());
        c.trust(&root).unwrap();
        assert!(Store::open_file(file).get(&root).is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
