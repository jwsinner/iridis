//! The project's own files cached across opens (ticket P-03, ADR 0303).
//!
//! One entry per project root (`p-<key>.idx` next to the dependency entries, pruned with
//! them), keyed by the dependency cache's facts version and the root path. It holds the
//! rows of every project file (outside `deps/`) and each file's `lstat` fields taken by
//! the walk *before* the file was read. On the next open the walk `lstat`s each project
//! file (never reads it) and looks it up; a file whose fields are unchanged gets its rows
//! from the entry, runs of consecutive hits forming one job for a worker. Anything else
//! (new, changed, or racy: modified within 2 s of the walk) is scanned as usual, and the
//! entry is rewritten when anything differed. The result equals a fresh scan
//! (`tests/project_cache.rs`).
//!
//! Layout: a [`format`] entry of kind [`Kind::Project`] (paths relative to the root, rows
//! sorted by file), followed by `files × 6 × u64` stat fields (all zero: never matches)
//! and the xxh3-64 of that section. The dependency entry's checks apply, plus: the trailer
//! has exactly that length and checksum, rows are sorted by file, paths are unique.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use xxhash_rust::xxh3::xxh3_64;

use super::format::{self, Kind, Row};
use super::{RACY, entry_path, read_entry, rel_of, stat_fields};
use crate::intern::NameId;
use crate::table::{Candidate, FileId, SymbolTable};
use crate::workspace::{CachedPaths, Infos};

/// Most files in one cached job (several workers share a large project).
const MAX_RUN: usize = 32;
const STAT_REC: usize = 48;

/// A decoded, checked project entry.
#[derive(Debug)]
pub(crate) struct ProjectEntry {
    bytes: Vec<u8>,
    /// Length of the format entry (the stat trailer follows).
    entry_len: usize,
    /// Saved file indices ordered by path.
    by_path: Vec<u32>,
    /// Saved paths (a copy, so a lookup does not re-check the entry's text).
    rel_text: String,
    rel_ends: Vec<u32>,
    /// First row of each saved file, plus the total.
    row_starts: Vec<u32>,
}

impl ProjectEntry {
    fn decode(bytes: Vec<u8>, key: u128) -> Option<ProjectEntry> {
        if bytes.len() < 64 {
            return None;
        }
        let mut l = [0u8; 8];
        l.copy_from_slice(&bytes[48..56]);
        let entry_len = usize::try_from(u64::from_le_bytes(l))
            .ok()?
            .checked_add(64)?;
        if entry_len > bytes.len() {
            return None;
        }
        let e = format::decode(&bytes[..entry_len], Kind::Project, key)?;
        let n = e.files();
        let trailer = &bytes[entry_len..];
        if trailer.len() != n.checked_mul(STAT_REC)?.checked_add(8)? {
            return None;
        }
        let (stats, check) = trailer.split_at(n * STAT_REC);
        let mut c = [0u8; 8];
        c.copy_from_slice(check);
        if xxh3_64(stats) != u64::from_le_bytes(c) {
            return None;
        }
        let mut row_starts = Vec::with_capacity(n + 1);
        let mut f = 0usize;
        row_starts.push(0);
        for i in 0..e.rows() {
            let rf = e.row(i).file as usize;
            if rf < f {
                return None;
            }
            while f < rf {
                row_starts.push(i as u32);
                f += 1;
            }
        }
        while f < n {
            row_starts.push(e.rows() as u32);
            f += 1;
        }
        let mut rel_text = String::new();
        let mut rel_ends = Vec::with_capacity(n);
        for i in 0..n {
            rel_text.push_str(e.file(i).0);
            rel_ends.push(rel_text.len() as u32);
        }
        let mut entry = ProjectEntry {
            bytes: Vec::new(),
            entry_len,
            by_path: (0..n as u32).collect(),
            rel_text,
            rel_ends,
            row_starts,
        };
        let mut by_path = std::mem::take(&mut entry.by_path);
        by_path.sort_unstable_by(|&a, &b| entry.rel(a as usize).cmp(entry.rel(b as usize)));
        if by_path
            .windows(2)
            .any(|w| entry.rel(w[0] as usize) == entry.rel(w[1] as usize))
        {
            return None;
        }
        entry.by_path = by_path;
        entry.bytes = bytes;
        Some(entry)
    }

    fn view(&self) -> Option<format::Entry<'_>> {
        format::view(&self.bytes[..self.entry_len])
    }

    fn stat(&self, i: usize) -> [u64; 6] {
        let at = self.entry_len + i * STAT_REC;
        let mut out = [0u64; 6];
        for (k, v) in out.iter_mut().enumerate() {
            let mut a = [0u8; 8];
            a.copy_from_slice(&self.bytes[at + k * 8..at + k * 8 + 8]);
            *v = u64::from_le_bytes(a);
        }
        out
    }

    fn rel(&self, i: usize) -> &str {
        let start = if i == 0 {
            0
        } else {
            self.rel_ends[i - 1] as usize
        };
        &self.rel_text[start..self.rel_ends[i] as usize]
    }

    fn find(&self, rel: &str) -> Option<usize> {
        self.by_path
            .binary_search_by(|&i| self.rel(i as usize).cmp(rel))
            .ok()
            .map(|k| self.by_path[k] as usize)
    }
}

/// What a worker learned about one project file: its ID, its `lstat` fields (`None`:
/// racy or unreadable), and whether its rows came from the entry.
pub(crate) type FileCheck = (u32, Option<[u64; 6]>, bool);

/// Consecutive project files (file IDs `base..`), checked on a worker: each one whose
/// `lstat` fields match the entry gets its rows from it, the others are scanned.
#[derive(Debug)]
pub(crate) struct ProjectJob {
    entry: Option<Arc<ProjectEntry>>,
    root: Arc<PathBuf>,
    started: SystemTime,
    base: u32,
    paths: Vec<PathBuf>,
}

impl ProjectJob {
    /// The files, with their IDs.
    pub(crate) fn files(&self) -> impl Iterator<Item = (u32, &PathBuf)> + '_ {
        self.paths
            .iter()
            .enumerate()
            .map(|(k, p)| (self.base + k as u32, p))
    }

    /// `lstat`s file `path`: its fields (unless racy) and the saved file whose rows it
    /// can use, if any.
    pub(crate) fn check(&self, path: &Path) -> (Option<[u64; 6]>, Option<usize>) {
        let meta = fs::symlink_metadata(path).ok();
        let fields = meta.as_ref().map(stat_fields);
        let racy = meta.as_ref().is_none_or(|m| {
            m.modified()
                .ok()
                .and_then(|t| self.started.duration_since(t).ok())
                .is_none_or(|age| age < RACY)
        });
        let fields = fields.filter(|_| !racy);
        let hit = match (&self.entry, fields) {
            (Some(s), Some(f)) => rel_of(path, &self.root)
                .and_then(|rel| s.find(&rel))
                .filter(|&i| s.stat(i) == f),
            _ => None,
        };
        (fields, hit)
    }

    /// Adds saved file `i`'s rows to a worker's shard as file `id` at `path`. `remap` maps the
    /// entry's name IDs to the shard's, filled as names are met and kept across this
    /// worker's jobs.
    pub(crate) fn load(
        &self,
        (i, id, path): (usize, u32, &Path),
        table: &mut SymbolTable,
        infos: &mut Infos,
        paths: &mut CachedPaths,
        remap: &mut Vec<u32>,
    ) {
        let Some(entry) = &self.entry else { return };
        let Some(e) = entry.view() else { return };
        if remap.len() != e.names() {
            remap.clear();
            remap.resize(e.names(), u32::MAX);
        }
        let (_, bytes, errs) = e.file(i);
        infos.push((id, bytes, errs));
        paths.push((id, path.to_path_buf(), false));
        let mut map = |table: &mut SymbolTable, n: u32| -> NameId {
            if n == NameId::NONE.0 {
                return NameId::NONE;
            }
            let Some(slot) = remap.get_mut(n as usize) else {
                return NameId::NONE;
            };
            if *slot == u32::MAX {
                *slot = table.intern_name(e.name(n as usize)).0;
            }
            NameId(*slot)
        };
        for r in entry.row_starts[i] as usize..entry.row_starts[i + 1] as usize {
            let r = e.row(r);
            let (module, name) = (map(table, r.module), map(table, r.name));
            table.push_row(Candidate {
                module,
                name,
                file: FileId(id),
                line: r.line,
                col: r.col,
                kind: r.kind,
                arity_min: r.arity_min,
                arity_max: r.arity_max,
                is_dependency: false,
            });
        }
    }
}

/// The project cache's side of one index.
#[derive(Debug)]
pub(crate) struct ProjectWalk {
    root: Arc<PathBuf>,
    path: PathBuf,
    key: u128,
    started: SystemTime,
    saved: Option<Arc<ProjectEntry>>,
    run: Option<ProjectJob>,
    /// What the workers found, by file.
    checks: Vec<FileCheck>,
    pub(crate) hits: usize,
    pub(crate) misses: usize,
    pub(crate) discarded: bool,
}

impl ProjectWalk {
    /// Reads the entry for `root` from `dir` (a bad one is deleted).
    pub(crate) fn new(root: &Path, dir: &Path, key: u128, started: SystemTime) -> ProjectWalk {
        let path = entry_path(dir, Kind::Project, key);
        let mut discarded = false;
        let saved = read_entry(&path, started).and_then(|b| {
            let e = ProjectEntry::decode(b, key);
            if e.is_none() {
                discarded = true;
                let _ = fs::remove_file(&path);
            }
            e.map(Arc::new)
        });
        ProjectWalk {
            root: Arc::new(root.to_path_buf()),
            path,
            key,
            started,
            saved,
            run: None,
            checks: Vec::new(),
            hits: 0,
            misses: 0,
            discarded,
        }
    }

    /// Project file `path`, to get file ID `id`; returns a full run to publish.
    pub(crate) fn push(&mut self, path: PathBuf, id: u32) -> Option<Box<ProjectJob>> {
        let extends = self
            .run
            .as_ref()
            .is_some_and(|r| r.paths.len() < MAX_RUN && r.base + r.paths.len() as u32 == id);
        let done = if extends { None } else { self.flush() };
        match &mut self.run {
            Some(r) => r.paths.push(path),
            None => {
                self.run = Some(ProjectJob {
                    entry: self.saved.clone(),
                    root: self.root.clone(),
                    started: self.started,
                    base: id,
                    paths: vec![path],
                })
            }
        }
        done
    }

    /// The run in progress, ended (before any file that is not part of it).
    pub(crate) fn flush(&mut self) -> Option<Box<ProjectJob>> {
        self.run.take().map(Box::new)
    }

    /// Takes the workers' findings.
    pub(crate) fn absorb(&mut self, checks: impl IntoIterator<Item = Vec<FileCheck>>) {
        for c in checks {
            self.checks.extend(c);
        }
        self.hits = self.checks.iter().filter(|c| c.2).count();
        self.misses = self.checks.len() - self.hits;
    }

    /// The entry to write for `table` (`None` when the saved one is still exact, or the
    /// project has a file that cannot be stored).
    pub(crate) fn finish(&self, table: &SymbolTable) -> Option<(PathBuf, Vec<u8>)> {
        let files = table.files();
        let saved_files = self
            .saved
            .as_ref()
            .and_then(|s| s.view())
            .map(|e| e.files());
        let project = files.iter().filter(|f| !f.is_dependency).count();
        if self.misses == 0 && saved_files == Some(project) {
            return None;
        }
        let mut stat_of = vec![None; files.len()];
        for &(id, s, _) in &self.checks {
            if let Some(slot) = stat_of.get_mut(id as usize) {
                *slot = s;
            }
        }
        // Local index of each project file.
        let mut local = vec![u32::MAX; files.len()];
        let mut rel_files = Vec::with_capacity(project);
        let mut stats = Vec::with_capacity(project * STAT_REC + 8);
        for (id, f) in files.iter().enumerate() {
            if f.is_dependency {
                continue;
            }
            let rel = rel_of(&f.path, &self.root)?;
            local[id] = rel_files.len() as u32;
            // A file that could not be read has no rows to trust: never a hit.
            let s = stat_of[id].filter(|_| f.live).unwrap_or([0; 6]);
            for v in s {
                stats.extend_from_slice(&v.to_le_bytes());
            }
            rel_files.push((rel, f.bytes, f.error_nodes));
        }
        let mut names: Vec<&str> = Vec::new();
        let mut name_local = vec![u32::MAX; table.names().len()];
        let mut intern = |id: NameId| -> u32 {
            if !id.is_some() {
                return NameId::NONE.0;
            }
            let slot = &mut name_local[id.0 as usize];
            if *slot == u32::MAX {
                *slot = names.len() as u32;
                names.push(table.name(id));
            }
            *slot
        };
        let mut rows: Vec<Row> = table
            .candidates()
            .iter()
            .filter(|c| local[c.file.0 as usize] != u32::MAX)
            .map(|c| Row {
                module: intern(c.module),
                name: intern(c.name),
                file: local[c.file.0 as usize],
                line: c.line,
                col: c.col,
                kind: c.kind,
                arity_min: c.arity_min,
                arity_max: c.arity_max,
            })
            .collect();
        rows.sort_by_key(|r| r.file);
        let mut bytes = format::encode(Kind::Project, self.key, 0, &rel_files, &names, &rows);
        let check = xxh3_64(&stats);
        bytes.extend_from_slice(&stats);
        bytes.extend_from_slice(&check.to_le_bytes());
        Some((self.path.clone(), bytes))
    }
}
