//! The set of open documents, and the recovery-snapshot schedule.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ropey::Rope;

use crate::document::{Document, SyncError};
use crate::id::{DocId, Version};
use crate::io::{LoadedFile, SaveError};
use crate::recovery::{self, Job, Recovered, RecoveryWriter, SnapshotJob};

/// When recovery snapshots are taken, in [`DocStore::tick`]s (the GUI ticks on a timer,
/// e.g. once a second).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecoveryPolicy {
    /// A dirty document unchanged for this many ticks is snapshotted (typing paused).
    pub idle_ticks: u32,
    /// A document dirty and changing for this many ticks is snapshotted anyway (long
    /// typing runs), bounding what a crash can lose.
    pub max_ticks: u32,
}

impl Default for RecoveryPolicy {
    fn default() -> Self {
        RecoveryPolicy {
            idle_ticks: 1,
            max_ticks: 10,
        }
    }
}

struct Slot {
    generation: u32,
    doc: Option<Document>,
    /// Ticks since the document became dirty without a snapshot.
    dirty_ticks: u32,
    idle_ticks: u32,
}

/// A document opened with a view, and the decoded text the store no longer needs (hand it
/// to a consumer that wants an owned `String`, such as ide-index's `ParsedFile::new`).
#[derive(Debug)]
pub struct Opened {
    /// The new document.
    pub id: DocId,
    /// The file's text, moved out of the `LoadedFile`.
    pub text: String,
}

/// All open documents of the process (owned by one thread, the UI thread in the GUI; no
/// locks — background work gets [`Snapshot`](crate::Snapshot)s).
///
/// Invariants: at most one document per path (paths are compared as given: pass canonical
/// paths); ids are never reused (see [`DocId`]); with recovery enabled, a dirty document's
/// unsaved text reaches its snapshot file within `max_ticks` ticks, and a clean or closed
/// document's snapshot file is deleted.
pub struct DocStore {
    slots: Vec<Slot>,
    free: Vec<u32>,
    recovery: Option<RecoveryWriter>,
    policy: RecoveryPolicy,
    held: Held,
}

impl Default for DocStore {
    fn default() -> Self {
        DocStore::new()
    }
}

impl DocStore {
    /// A store without recovery snapshots.
    pub fn new() -> DocStore {
        DocStore {
            slots: Vec::new(),
            free: Vec::new(),
            recovery: None,
            policy: RecoveryPolicy::default(),
            held: Held::default(),
        }
    }

    /// A store writing recovery snapshots to `dir` (created if needed; in the GUI
    /// `<app-data>/recovery`) on a background thread. Read leftovers from a crash first
    /// with [`recovery::scan`](crate::recovery::scan).
    pub fn with_recovery(dir: impl Into<PathBuf>) -> io::Result<DocStore> {
        let mut s = DocStore::new();
        s.recovery = Some(RecoveryWriter::spawn(dir.into())?);
        Ok(s)
    }

    /// Changes the snapshot schedule.
    pub fn set_recovery_policy(&mut self, policy: RecoveryPolicy) {
        self.policy = policy;
    }

    /// The recovery directory, if snapshots are enabled.
    pub fn recovery_dir(&self) -> Option<&Path> {
        self.recovery.as_ref().map(|r| r.dir())
    }

    fn alloc(&mut self) -> DocId {
        if let Some(index) = self.free.pop() {
            let s = &mut self.slots[index as usize];
            s.generation += 1;
            DocId {
                index,
                generation: s.generation,
            }
        } else {
            let index = u32::try_from(self.slots.len()).expect("fewer than 2^32 documents");
            self.slots.push(Slot {
                generation: 0,
                doc: None,
                dirty_ticks: 0,
                idle_ticks: 0,
            });
            DocId {
                index,
                generation: 0,
            }
        }
    }

    fn install(&mut self, mut doc: Document) -> DocId {
        let id = doc.id();
        let key = match doc.path() {
            Some(p) => recovery::key_for_path(p),
            None => recovery::key_for_untitled(id),
        };
        // Two open documents of one path (a tab kept after Move to Trash, and a new tab of a
        // file made again at that path) must not share a snapshot file: each would overwrite
        // the other's text, and closing one would delete the other's snapshot. The second
        // gets a key of its own; triage reads the path from the snapshot, not its name.
        let taken = self
            .slots
            .iter()
            .filter_map(|s| s.doc.as_ref())
            .any(|d| d.recovery.key == key);
        doc.recovery.key = if taken {
            recovery::key_for_untitled(id)
        } else {
            key
        };
        let s = &mut self.slots[id.index as usize];
        s.doc = Some(doc);
        s.dirty_ticks = 0;
        s.idle_ticks = 0;
        id
    }

    /// Opens `path` headless (the store builds the rope), or returns the document already
    /// open for it.
    pub fn open(&mut self, path: impl Into<PathBuf>) -> io::Result<DocId> {
        let path = path.into();
        if let Some(id) = self.find(&path) {
            return Ok(id);
        }
        let file = LoadedFile::read(path)?;
        Ok(self.open_file(file))
    }

    /// Opens a loaded file headless (builds the rope from its text).
    pub fn open_file(&mut self, file: LoadedFile) -> DocId {
        let id = self.alloc();
        let rope = Rope::from_str(&file.text);
        self.install(Document::from_parts(id, file, rope, false))
    }

    /// Opens a loaded file whose text an editor view already holds (`EditorState::
    /// set_value(file.text())` first), adopting the view's rope instead of building one
    /// (ADR 0121). Fails with [`SyncError::ViewDiffers`] if the view's text is not the
    /// file's text byte for byte (one compare, ~40 µs per MB): the editor must not
    /// normalize anything, or saving would change the file.
    pub fn open_viewed(
        &mut self,
        mut file: LoadedFile,
        view_text: &Rope,
    ) -> Result<Opened, SyncError> {
        if *view_text != file.text.as_str() {
            return Err(SyncError::ViewDiffers);
        }
        let text = std::mem::take(&mut file.text);
        let id = self.alloc();
        let id = self.install(Document::from_parts(id, file, view_text.clone(), true));
        Ok(Opened { id, text })
    }

    /// A new untitled document with `text` (dirty unless empty).
    pub fn create(&mut self, text: &str) -> DocId {
        let id = self.alloc();
        let file = LoadedFile::untitled(text);
        let rope = Rope::from_str(text);
        self.install(Document::from_parts(id, file, rope, false))
    }

    /// The document open for `path` (linear scan: open documents are few; not a hot path).
    pub fn find(&self, path: &Path) -> Option<DocId> {
        self.iter().find(|d| d.path() == Some(path)).map(|d| d.id())
    }

    /// The document, if `id` is still open.
    pub fn get(&self, id: DocId) -> Option<&Document> {
        let s = self.slots.get(id.index as usize)?;
        if s.generation != id.generation {
            return None;
        }
        s.doc.as_ref()
    }

    /// The document, mutably, if `id` is still open.
    pub fn get_mut(&mut self, id: DocId) -> Option<&mut Document> {
        let s = self.slots.get_mut(id.index as usize)?;
        if s.generation != id.generation {
            return None;
        }
        s.doc.as_mut()
    }

    /// Open documents, in slot order.
    pub fn iter(&self) -> impl Iterator<Item = &Document> {
        self.slots.iter().filter_map(|s| s.doc.as_ref())
    }

    /// Number of open documents.
    pub fn len(&self) -> usize {
        self.slots.iter().filter(|s| s.doc.is_some()).count()
    }

    /// No document is open.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Closes a document (after the UI asked about unsaved changes) and deletes its
    /// recovery snapshot.
    pub fn close(&mut self, id: DocId) -> Option<Document> {
        let s = self.slots.get_mut(id.index as usize)?;
        if s.generation != id.generation {
            return None;
        }
        let doc = s.doc.take()?;
        self.free.push(id.index);
        if doc.recovery.on_disk
            && let Some(w) = &self.recovery
        {
            w.send(Job::Delete {
                key: doc.recovery.key,
            });
        }
        Some(doc)
    }

    /// Closes a document as [`close`](Self::close) does, but never waits for room in the
    /// snapshot writer's queue: when it is full (a writer stuck on a hung disk), the delete of
    /// the document's snapshot is skipped. For a system end, where a wait could keep the work
    /// still to do from being done (ADR 1363); a snapshot left behind is dropped by the next
    /// start's triage when its text is the file's.
    pub fn close_without_waiting(&mut self, id: DocId) -> Option<Document> {
        let s = self.slots.get_mut(id.index as usize)?;
        if s.generation != id.generation {
            return None;
        }
        let doc = s.doc.take()?;
        self.free.push(id.index);
        if doc.recovery.on_disk
            && let Some(w) = &self.recovery
        {
            let _ = w.try_send(Job::Delete {
                key: doc.recovery.key,
            });
        }
        Some(doc)
    }

    /// Closes a document, keeping its unsaved text: a dirty document's text is written as a
    /// snapshot to `to` (a file of its own, e.g. in the recovery folder's `held/`, so a
    /// later document of the same path cannot overwrite it), then its own snapshot is
    /// deleted. A clean document closes as [`close`](Self::close) does. The write happens
    /// on the snapshot thread, in order after any snapshot already queued. Returns `None`
    /// for an unknown id; without recovery a dirty document's text is not kept (logged).
    pub fn close_keeping(&mut self, id: DocId, to: PathBuf) -> Option<Document> {
        let dirty = self.get_mut(id)?.refresh_dirty();
        if !dirty {
            return self.close(id);
        }
        let s = self.slots.get_mut(id.index as usize)?;
        let doc = s.doc.take()?;
        self.free.push(id.index);
        let Some(w) = &self.recovery else {
            return Some(doc);
        };
        let snap = doc.snapshot();
        self.held.queued += 1;
        w.send(Job::Keep {
            job: SnapshotJob {
                key: doc.recovery.key,
                doc: snap.doc,
                version: snap.version,
                rope: snap.rope,
                encoding: snap.encoding,
                path: snap.path,
                disk: snap.disk,
            },
            to,
        });
        Some(doc)
    }

    /// Saves a document on the calling thread (see [`Document::save`]); its recovery
    /// snapshot is deleted at the next tick.
    pub fn save(&mut self, id: DocId) -> Result<Version, SaveError> {
        let doc = self.get_mut(id).ok_or(SaveError::NoPath)?;
        doc.save()
    }

    /// Restores a recovered snapshot headless: opens its file (or an empty document with
    /// its path if the file is gone) and replaces the text with the snapshot's, leaving
    /// the document dirty. Deletes the snapshot file once its text is in the document (a
    /// new snapshot follows at the next ticks). The GUI instead opens the file with a view
    /// and applies `recovered.text` through the editor (README, "Recovery").
    pub fn restore(&mut self, rec: &Recovered) -> io::Result<DocId> {
        let id = match &rec.path {
            Some(p) if p.exists() => self.open(p.clone())?,
            Some(p) => {
                let mut f = LoadedFile::untitled("");
                f.path = Some(p.clone());
                f.encoding = rec.encoding;
                self.open_file(f)
            }
            None => self.create(""),
        };
        let doc = self.get_mut(id).expect("just opened");
        let len = doc.len();
        doc.replace(0..len, &rec.text)
            .map_err(|e| io::Error::other(e.to_string()))?;
        rec.discard()?;
        Ok(id)
    }

    /// Drives recovery snapshots; call on a timer from the owning thread (e.g. every
    /// second). Bounded work: at most one snapshot in flight per document, a bounded
    /// queue (a full queue defers to the next tick), O(1) per document on this thread.
    pub fn tick(&mut self) {
        let Some(w) = &self.recovery else {
            return;
        };
        while let Some(ack) = w.try_ack() {
            Self::on_ack(&mut self.slots, &mut self.held, ack);
        }
        for s in &mut self.slots {
            let Some(doc) = &mut s.doc else { continue };
            let (dirty, v) = (doc.is_dirty(), doc.version());
            let r = &mut doc.recovery;
            if r.in_flight {
                continue;
            }
            if !dirty {
                if r.on_disk && w.try_send(Job::Delete { key: r.key }) {
                    r.on_disk = false;
                    r.queued = None;
                    r.written = None;
                }
                s.dirty_ticks = 0;
                s.idle_ticks = 0;
                continue;
            }
            if r.queued == Some(v) {
                continue;
            }
            if r.seen_at_tick == Some(v) {
                s.idle_ticks += 1;
            } else {
                s.idle_ticks = 0;
            }
            s.dirty_ticks += 1;
            r.seen_at_tick = Some(v);
            if s.idle_ticks < self.policy.idle_ticks && s.dirty_ticks < self.policy.max_ticks {
                continue;
            }
            if w.try_send(write_job(doc)) {
                queued(s, v);
            }
        }
    }

    /// Records `ack`. Returns whether it was a failed write of a document's snapshot as it
    /// still is (not of a kept text, not of a snapshot gone stale meanwhile).
    fn on_ack(slots: &mut [Slot], held: &mut Held, ack: recovery::Ack) -> bool {
        if ack.held {
            // A kept text (`close_keeping`): its document has left the store.
            if ack.ok {
                held.written += 1;
            } else {
                held.failed += 1;
            }
            return false;
        }
        let Some(s) = slots.get_mut(ack.doc.index as usize) else {
            return false;
        };
        if s.generation != ack.doc.generation {
            return false;
        }
        let Some(doc) = &mut s.doc else {
            return false;
        };
        let r = &mut doc.recovery;
        r.in_flight = false;
        // `queued` is cleared when the snapshot went stale while this write was in flight
        // (the document moved, or a save recorded a new stamp: ADRs 1360, 1361): the write
        // landed with the old path or stamp, and does not count either way.
        if r.queued != Some(ack.version) {
            return false;
        }
        if ack.ok {
            r.written = Some(ack.version);
            false
        } else {
            // Retry at a later tick.
            r.queued = None;
            true
        }
    }

    /// The texts of closed documents kept with [`close_keeping`](Self::close_keeping),
    /// counted since the store was made: queued, and acknowledged as written or failed.
    pub fn held(&self) -> Held {
        self.held
    }

    /// Waits until every queued snapshot is written (tests, and before a deliberate exit
    /// that keeps unsaved documents). Returns `false` on timeout.
    pub fn flush_recovery(&mut self, timeout: Duration) -> bool {
        let Some(w) = &self.recovery else {
            return true;
        };
        let deadline = Instant::now() + timeout;
        loop {
            if !self
                .slots
                .iter()
                .any(|s| s.doc.as_ref().is_some_and(|d| d.recovery.in_flight))
            {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            match w.ack_timeout(deadline - now) {
                Some(ack) => {
                    Self::on_ack(&mut self.slots, &mut self.held, ack);
                }
                None => return false,
            }
        }
    }

    /// Snapshot of every dirty document right now, bypassing the idle schedule (e.g. when
    /// the OS announces shutdown), then waits up to `timeout` for the writes. `true` when
    /// every dirty document's current text is on disk (always, without recovery: there is
    /// nothing to wait for). See [`snapshot_all_by`](Self::snapshot_all_by).
    pub fn snapshot_all(&mut self, timeout: Duration) -> bool {
        self.recovery.is_none() || self.snapshot_all_by(Instant::now() + timeout).all()
    }

    /// Writes every dirty document's current text to its snapshot, bypassing the idle
    /// schedule, and waits for the writes until `deadline` (one deadline for all of them:
    /// a system end shares one budget, ADR 1333). As many as the writer's queue holds are
    /// queued at once; the rest follow as it drains (ADR 1331). A write of the current version
    /// that fails is not tried again here, and is not counted; one of an older version does
    /// not stop the current one (ADR 1362). Texts kept with
    /// [`close_keeping`](Self::close_keeping) and not yet acknowledged are waited for too
    /// (see [`held`](Self::held)). Without recovery nothing is written.
    pub fn snapshot_all_by(&mut self, deadline: Instant) -> Snapshots {
        let mut failed: Vec<(DocId, Version)> = Vec::new();
        if let Some(w) = &self.recovery {
            loop {
                while let Some(ack) = w.try_ack() {
                    let (doc, version) = (ack.doc, ack.version);
                    if Self::on_ack(&mut self.slots, &mut self.held, ack) {
                        failed.push((doc, version));
                    }
                }
                let mut waiting = self.held.pending() > 0;
                let mut full = false;
                for s in &mut self.slots {
                    let Some(doc) = &mut s.doc else { continue };
                    let v = doc.version();
                    let r = &doc.recovery;
                    if !doc.is_dirty() || r.written == Some(v) || failed.contains(&(doc.id(), v)) {
                        continue;
                    }
                    waiting = true;
                    if r.in_flight || full {
                        continue;
                    }
                    if w.try_send(write_job(doc)) {
                        queued(s, v);
                    } else {
                        full = true;
                    }
                }
                let now = Instant::now();
                if !waiting || now >= deadline {
                    break;
                }
                match w.ack_timeout(deadline - now) {
                    Some(ack) => {
                        let (doc, version) = (ack.doc, ack.version);
                        if Self::on_ack(&mut self.slots, &mut self.held, ack) {
                            failed.push((doc, version));
                        }
                    }
                    None => break,
                }
            }
        }
        let mut out = Snapshots::default();
        for doc in self.iter().filter(|d| d.is_dirty()) {
            out.dirty += 1;
            if self.recovery.is_some() && doc.recovery.written == Some(doc.version()) {
                out.written += 1;
            }
        }
        out
    }
}

/// What [`DocStore::snapshot_all_by`] wrote.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Snapshots {
    /// Dirty documents.
    pub dirty: usize,
    /// Of them, those whose current text the writer acknowledged as on disk.
    pub written: usize,
}

impl Snapshots {
    /// Every dirty document's text is on disk.
    pub fn all(&self) -> bool {
        self.written == self.dirty
    }
}

/// The texts [`DocStore::close_keeping`] kept, since the store was made (ADR 1364).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Held {
    /// Queued for the writer.
    pub queued: usize,
    /// Of them, acknowledged as on disk.
    pub written: usize,
    /// Of them, acknowledged as not written (neither the target nor the fallback could be
    /// written).
    pub failed: usize,
}

impl Held {
    /// Queued and not acknowledged yet.
    pub fn pending(&self) -> usize {
        self.queued.saturating_sub(self.written + self.failed)
    }
}

/// The write of `doc`'s current text to its snapshot.
fn write_job(doc: &Document) -> Job {
    let snap = doc.snapshot();
    Job::Write(SnapshotJob {
        key: doc.recovery.key,
        doc: snap.doc,
        version: snap.version,
        rope: snap.rope,
        encoding: snap.encoding,
        path: snap.path,
        disk: snap.disk,
    })
}

/// `s`'s document has a write of version `v` queued.
fn queued(s: &mut Slot, v: Version) {
    if let Some(doc) = &mut s.doc {
        let r = &mut doc.recovery;
        r.in_flight = true;
        r.queued = Some(v);
        r.on_disk = true;
    }
    s.dirty_ticks = 0;
    s.idle_ticks = 0;
}
