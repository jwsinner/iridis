//! The GUI's language client (C-04): one [`Client`] per window, shared (`Rc<RefCell>`, UI
//! thread only) between [`crate::services::ProjectServices`], which owns the Expert session's
//! lifecycle, and [`crate::editor::Editors`], which keeps open documents in sync and makes
//! the requests behind hover, completion, definition and references.
//!
//! **Nothing here blocks the UI thread** (ADR 0241): every `ide_lsp::Session` call posts to
//! the session thread. Results come back as `Pending` tickets; [`Client::track`] turns one
//! into an awaitable channel that [`Client::poll_waiters`] fills when the session's waker
//! fires (the waker posts to a bounded(1) channel the services drain on the UI thread, so
//! wakes coalesce and nothing polls on a timer).
//!
//! **Document versions are ide-doc's** (ADR 0121 step 5): a tab sends `didOpen` with the
//! document's version and, at most every [`FLUSH`], one `didChange` with every edit since
//! the last one, pulled from the document's change log with an `ide_doc::Cursor`.

pub mod markdown;
pub mod providers;
pub mod snippet;

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::SharedString;
use ide_lsp::{Capabilities, LspError, Pending, Session, TextChange};

/// Longest time edits wait before they are sent to Expert as one `didChange` (throttle, not
/// debounce: a steady typist's edits reach Expert every `FLUSH`). Requests flush first, so
/// they never wait for it.
pub const FLUSH: Duration = Duration::from_millis(40);

/// The shared client.
pub type Shared = Rc<RefCell<Client>>;

/// Expert's state as the status bar shows it.
#[derive(Clone, Debug, PartialEq)]
pub enum ExpertState {
    /// Not running, with why ("folder not trusted", "toolchain not usable: …").
    Off(SharedString),
    /// Trusted; waiting for the toolchain to resolve.
    Waiting,
    /// Expert is not installed and may not be downloaded yet (the consent prompt is up).
    NeedsConsent,
    /// Downloading Expert (consent given); percent when the size is known.
    Downloading(Option<u8>),
    /// Started; `initialize` in flight.
    Starting,
    /// Ready but Expert reports work in progress (`$/progress`): its title and percent.
    Busy(SharedString, Option<u32>),
    /// Running, but its watchdog says it looks stuck or looping (ADR 1082): why. Requests
    /// are still sent; the status item offers Restart.
    Stuck(SharedString),
    /// Ready and idle.
    Ready,
    /// Expert exited; restarting in that long (`None`: the restart policy gave up).
    Crashed {
        /// Exit description.
        reason: SharedString,
        /// Time to the restart.
        restart_in: Option<Duration>,
    },
    /// No server: provisioning, spawn or initialize failed, or it kept crashing.
    Failed(SharedString),
    /// Another Iridis window is building or starting Expert's engine in the same cache
    /// folder: this one starts once it is done (ADR 1232).
    WaitingForEngine,
    /// Expert runs, but its engine did not build or start (Expert's log line): no
    /// definitions, completion or diagnostics until a restart (ADR 1232).
    NoEngine(SharedString),
}

impl ExpertState {
    /// The status bar's text.
    pub fn label(&self) -> SharedString {
        match self {
            Self::Off(_) => "Expert: off".into(),
            Self::Waiting => "Expert: waiting for toolchain".into(),
            Self::NeedsConsent => "Expert: not installed".into(),
            Self::Downloading(Some(p)) => format!("Expert: downloading {p}%").into(),
            Self::Downloading(None) => "Expert: downloading".into(),
            Self::Starting => "Expert: starting".into(),
            Self::Busy(t, Some(p)) => format!("Expert: {t} {p}%").into(),
            Self::Busy(t, None) => format!("Expert: {t}").into(),
            Self::Ready => "Expert: ready".into(),
            Self::Stuck(_) => "Expert looks stuck. Restart?".into(),
            Self::Crashed {
                restart_in: Some(d),
                ..
            } => format!(
                "Expert crashed: restarting in {:.0} s",
                d.as_secs_f64().ceil()
            )
            .into(),
            Self::Crashed { .. } => "Expert crashed".into(),
            Self::Failed(_) => "Expert: failed".into(),
            Self::WaitingForEngine => "Expert: waiting for another window".into(),
            Self::NoEngine(_) => "Expert: engine failed. Restart?".into(),
        }
    }

    /// Whether requests can be made now.
    pub fn accepts_requests(&self) -> bool {
        matches!(self, Self::Ready | Self::Busy(..) | Self::Stuck(_))
    }
}

/// See the module docs.
pub struct Client {
    session: Option<Session>,
    /// Bumped whenever the session is replaced (open, trust, revoke): tabs reopen their
    /// documents in a new session.
    generation: u64,
    caps: Option<Arc<Capabilities>>,
    /// Last version sent per document (open or change).
    versions: HashMap<PathBuf, i32>,
    waiters: Vec<Box<dyn FnMut() -> bool>>,
    state: ExpertState,
    /// Last crash's stderr tail and reason (for the details dialog).
    last_crash: Option<(SharedString, SharedString)>,
}

impl Client {
    /// No session.
    pub fn new() -> Shared {
        Rc::new(RefCell::new(Client {
            session: None,
            generation: 0,
            caps: None,
            versions: HashMap::new(),
            waiters: Vec::new(),
            state: ExpertState::Off("folder not trusted".into()),
            last_crash: None,
        }))
    }

    /// Installs (or removes) the session; returns the previous one, for the caller to stop
    /// off the UI thread. Pending requests of the old session end (their channels close).
    pub fn set_session(&mut self, s: Option<Session>) -> Option<Session> {
        self.generation += 1;
        self.caps = None;
        self.versions.clear();
        self.waiters.clear();
        std::mem::replace(&mut self.session, s)
    }

    /// The session, if any (it may not be ready yet; see [`Client::state`]).
    pub fn session(&self) -> Option<&Session> {
        self.session.as_ref()
    }

    /// See the field.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// What the server advertised (once ready).
    pub fn caps(&self) -> Option<&Arc<Capabilities>> {
        self.caps.as_ref()
    }

    /// Records the server's capabilities (`Status::Ready`).
    pub fn set_caps(&mut self, caps: Arc<Capabilities>) {
        self.caps = Some(caps);
    }

    /// Expert's state.
    pub fn state(&self) -> &ExpertState {
        &self.state
    }

    /// Sets the state; true if it changed.
    pub fn set_state(&mut self, s: ExpertState) -> bool {
        if self.state == s {
            return false;
        }
        self.state = s;
        true
    }

    /// The last crash: (reason, stderr tail).
    pub fn last_crash(&self) -> Option<&(SharedString, SharedString)> {
        self.last_crash.as_ref()
    }

    /// Records a crash.
    pub fn set_last_crash(&mut self, reason: SharedString, stderr: SharedString) {
        self.last_crash = Some((reason, stderr));
    }

    /// Whether requests can be made.
    pub fn ready(&self) -> bool {
        self.session.is_some() && self.state.accepts_requests()
    }

    /// Opens `path` at `version` with `text` (replacing an open one).
    pub fn open(&mut self, path: &Path, version: i32, text: String) {
        if let Some(s) = &self.session {
            s.open(path, version, text);
            self.versions.insert(path.to_owned(), version);
        }
    }

    /// Sends `changes` taking the document to `version`.
    pub fn change(&mut self, path: &Path, version: i32, changes: Vec<TextChange>) {
        if let Some(s) = &self.session
            && let Some(v) = self.versions.get_mut(path)
            && version > *v
        {
            s.change(path, version, changes);
            *v = version;
        }
    }

    /// The document was saved.
    pub fn save(&self, path: &Path) {
        if let Some(s) = &self.session
            && self.versions.contains_key(path)
        {
            s.save(path);
        }
    }

    /// Closes `path`.
    pub fn close(&mut self, path: &Path) {
        if self.versions.remove(path).is_some()
            && let Some(s) = &self.session
        {
            s.close(path);
        }
    }

    /// The last version sent for `path`, if it is open in the session.
    pub fn version(&self, path: &Path) -> Option<i32> {
        self.versions.get(path).copied()
    }

    /// An awaitable for `p`: filled by [`Client::poll_waiters`] when the result arrives.
    /// Dropping the receiver cancels the request at the next poll.
    pub fn track<T: 'static>(
        &mut self,
        p: Pending<T>,
    ) -> async_channel::Receiver<Result<T, LspError>> {
        let (tx, rx) = async_channel::bounded(1);
        let mut p = Some(p);
        self.waiters.push(Box::new(move || {
            let Some(pending) = p.as_mut() else {
                return true;
            };
            if tx.is_closed() {
                p = None; // dropping the ticket cancels the request
                return true;
            }
            match pending.try_take() {
                Some(r) => {
                    let _ = tx.try_send(r);
                    true
                }
                None => false,
            }
        }));
        rx
    }

    /// Delivers the results that have arrived (called on every session wake).
    pub fn poll_waiters(&mut self) {
        self.waiters.retain_mut(|w| !w());
    }
}

/// Whether Expert serves files with this extension (Elixir, scripts, templates).
pub fn is_lsp_file(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()),
        Some("ex" | "exs" | "heex" | "eex" | "leex")
    )
}

/// Maps byte range `r` through one edit (`start..old_end` replaced by `new_len` bytes): the
/// shifted range, or `None` when the edit touches it (the diagnostic is stale: ADR 0242).
/// An edit ending exactly where `r` starts, or starting exactly where it ends, touches it
/// (typing next to an identifier changes the identifier).
pub fn map_range(
    r: &std::ops::Range<usize>,
    start: usize,
    old_end: usize,
    new_len: usize,
) -> Option<std::ops::Range<usize>> {
    if start > r.end {
        return Some(r.clone());
    }
    if old_end < r.start {
        let shift = new_len as isize - (old_end - start) as isize;
        let s = (r.start as isize + shift) as usize;
        let e = (r.end as isize + shift) as usize;
        return Some(s..e);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_shift_or_go_stale() {
        let r = 10..15;
        // After: untouched.
        assert_eq!(map_range(&r, 16, 17, 3), Some(10..15));
        // Before: shifted by the size change.
        assert_eq!(map_range(&r, 2, 4, 5), Some(13..18));
        assert_eq!(map_range(&r, 2, 8, 0), Some(4..9));
        // Touching or overlapping: stale.
        assert_eq!(map_range(&r, 15, 15, 1), None);
        assert_eq!(map_range(&r, 9, 10, 0), None);
        assert_eq!(map_range(&r, 12, 13, 1), None);
        assert_eq!(map_range(&r, 0, 20, 0), None);
        // Zero-width diagnostic.
        assert_eq!(map_range(&(5..5), 5, 5, 1), None);
        assert_eq!(map_range(&(5..5), 1, 2, 0), Some(4..4));
    }

    #[test]
    fn lsp_files() {
        assert!(is_lsp_file(Path::new("/p/lib/a.ex")));
        assert!(is_lsp_file(Path::new("/p/test/a_test.exs")));
        assert!(is_lsp_file(Path::new("/p/lib/a.html.heex")));
        assert!(!is_lsp_file(Path::new("/p/README.md")));
        assert!(!is_lsp_file(Path::new("/p/mix.lock")));
    }
}
