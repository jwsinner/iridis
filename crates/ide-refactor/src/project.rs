//! The project as the planners see it: its own source files (never `deps/` or `_build/`),
//! each read from the editor's unsaved text when it has some, else from disk (ADR 0544).

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Extensions the planners read: Elixir sources and templates.
pub const EXTENSIONS: &[&str] = &["ex", "exs", "heex", "eex", "leex"];

/// Folders never walked (as the workspace index skips them), and `deps/` at any level.
fn skip_dir(name: &str) -> bool {
    ide_index::SKIP_DIRS.contains(&name) || name == "deps" || name.starts_with('.')
}

/// A project to refactor.
#[derive(Clone, Debug, Default)]
pub struct Project {
    /// The folder.
    pub root: PathBuf,
    /// Project-relative paths with `/`, sorted.
    pub files: Vec<String>,
    /// Unsaved editor text by relative path (what the user sees is what is refactored).
    pub overlays: BTreeMap<String, Arc<str>>,
    /// Each file as first read (by index in `files`): a plan reads a file once, however
    /// many passes look at it, and re-plans of one view read nothing again.
    cache: Arc<[std::sync::OnceLock<Option<Source>>]>,
}

/// One file's text.
#[derive(Clone, Debug)]
pub struct Source {
    /// The bytes on disk (`None`: not on disk).
    pub disk: Option<Arc<[u8]>>,
    /// The text the edits apply to: the unsaved buffer, or the file without its BOM.
    pub text: Arc<str>,
    /// The file starts with a UTF-8 byte order mark.
    pub bom: bool,
    /// From an unsaved buffer.
    pub unsaved: bool,
}

const BOM: &[u8] = b"\xEF\xBB\xBF";

impl Project {
    /// Lists the project's files (blocking).
    pub fn scan(root: &Path) -> io::Result<Project> {
        let mut files = Vec::new();
        let mut rel = String::new();
        walk(root, &mut rel, &mut files)?;
        files.sort();
        let cache = new_cache(files.len());
        Ok(Project {
            root: root.to_path_buf(),
            files,
            overlays: BTreeMap::new(),
            cache,
        })
    }

    /// With the editors' unsaved texts (absolute paths outside the project are ignored).
    pub fn with_overlays(
        mut self,
        overlays: impl IntoIterator<Item = (PathBuf, Arc<str>)>,
    ) -> Self {
        for (p, t) in overlays {
            if let Ok(r) = p.strip_prefix(&self.root) {
                let rel = r.to_string_lossy().replace('\\', "/");
                if !self.files.contains(&rel) && is_source(&rel) {
                    self.files.push(rel.clone());
                    self.files.sort();
                }
                self.overlays.insert(rel, t);
            }
        }
        self.cache = new_cache(self.files.len());
        self
    }

    /// Reads `rel` (the overlay when there is one), once. `None`: unreadable or not UTF-8.
    pub fn read(&self, rel: &str) -> Option<Source> {
        match self.files.binary_search_by(|f| f.as_str().cmp(rel)) {
            Ok(i) if self.cache.len() == self.files.len() => {
                self.cache[i].get_or_init(|| self.read_now(rel)).clone()
            }
            _ => self.read_now(rel),
        }
    }

    fn read_now(&self, rel: &str) -> Option<Source> {
        let disk = fs::read(self.root.join(rel)).ok().map(Arc::<[u8]>::from);
        if let Some(t) = self.overlays.get(rel) {
            let bom = disk.as_deref().is_some_and(|d| d.starts_with(BOM));
            return Some(Source {
                disk,
                text: t.clone(),
                bom,
                unsaved: true,
            });
        }
        let d = disk?;
        let bom = d.starts_with(BOM);
        let body = if bom { &d[3..] } else { &d[..] };
        let text: Arc<str> = std::str::from_utf8(body).ok()?.into();
        Some(Source {
            disk: Some(d),
            text,
            bom,
            unsaved: false,
        })
    }

    /// Whether `rel` exists (on disk or as a buffer).
    pub fn exists(&self, rel: &str) -> bool {
        self.overlays.contains_key(rel) || self.root.join(rel).exists()
    }

    /// Reads every file containing one of `needles` (a byte search before any parse), in
    /// parallel, and maps it with `f`. Results are in path order.
    pub fn scan_files<T: Send>(
        &self,
        needles: &[&str],
        only_elixir: bool,
        f: impl Fn(&str, &Source) -> Option<T> + Sync,
    ) -> (Vec<T>, ScanStats) {
        let files: Vec<&String> = self
            .files
            .iter()
            .filter(|r| !only_elixir || is_elixir(r))
            .collect();
        self.par_map(files, needles, f)
    }

    fn par_map<T: Send>(
        &self,
        files: Vec<&String>,
        needles: &[&str],
        f: impl Fn(&str, &Source) -> Option<T> + Sync,
    ) -> (Vec<T>, ScanStats) {
        let finders: Vec<memchr::memmem::Finder> = needles
            .iter()
            .filter(|n| !n.is_empty())
            .map(|n| memchr::memmem::Finder::new(n.as_bytes()))
            .collect();
        let threads = std::thread::available_parallelism()
            .map_or(4, |n| n.get())
            .clamp(1, 8)
            .min(files.len().max(1));
        // Work is taken one file at a time: the files that match cluster (one folder), so
        // fixed chunks would leave most threads idle.
        let next = std::sync::atomic::AtomicUsize::new(0);
        let read = std::sync::atomic::AtomicUsize::new(0);
        let matched = std::sync::atomic::AtomicUsize::new(0);
        let mut out: Vec<(usize, T)> = std::thread::scope(|s| {
            let handles: Vec<_> = (0..threads)
                .map(|_| {
                    let (f, finders, files) = (&f, &finders, &files);
                    let (next, read, matched) = (&next, &read, &matched);
                    s.spawn(move || {
                        let mut got = Vec::new();
                        loop {
                            let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            let Some(rel) = files.get(i) else { break };
                            let Some(src) = self.read(rel) else { continue };
                            read.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            let hit = finders.is_empty()
                                || finders
                                    .iter()
                                    .any(|fi| fi.find(src.text.as_bytes()).is_some());
                            if !hit {
                                continue;
                            }
                            matched.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            if let Some(t) = f(rel, &src) {
                                got.push((i, t));
                            }
                        }
                        got
                    })
                })
                .collect();
            handles
                .into_iter()
                .flat_map(|h| h.join().unwrap_or_default())
                .collect()
        });
        out.sort_by_key(|(i, _)| *i);
        let stats = ScanStats {
            files: files.len(),
            read: read.into_inner(),
            matched: matched.into_inner(),
        };
        (out.into_iter().map(|(_, t)| t).collect(), stats)
    }
}

fn new_cache(n: usize) -> Arc<[std::sync::OnceLock<Option<Source>>]> {
    (0..n).map(|_| std::sync::OnceLock::new()).collect()
}

/// What a scan read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScanStats {
    /// Files listed.
    pub files: usize,
    /// Files read.
    pub read: usize,
    /// Files containing a needle (parsed).
    pub matched: usize,
}

fn is_source(rel: &str) -> bool {
    rel.rsplit_once('.')
        .is_some_and(|(_, e)| EXTENSIONS.contains(&e))
}

/// `.ex` / `.exs`.
pub fn is_elixir(rel: &str) -> bool {
    rel.ends_with(".ex") || rel.ends_with(".exs")
}

fn walk(dir: &Path, rel: &mut String, out: &mut Vec<String>) -> io::Result<()> {
    let mut entries: Vec<fs::DirEntry> = fs::read_dir(dir)?.filter_map(Result::ok).collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let name = e.file_name();
        let Some(name) = name.to_str() else { continue };
        let Ok(ft) = e.file_type() else { continue };
        let len = rel.len();
        if !rel.is_empty() {
            rel.push('/');
        }
        rel.push_str(name);
        if ft.is_dir() {
            if !skip_dir(name) {
                // Unreadable folders are skipped, not fatal.
                let _ = walk(&e.path(), rel, out);
            }
        } else if ft.is_file() && is_source(name) {
            out.push(rel.clone());
        }
        rel.truncate(len);
    }
    Ok(())
}

impl Source {
    /// `text` as the bytes to write (the BOM put back).
    pub fn bytes_of(&self, text: &str) -> Vec<u8> {
        let mut b = Vec::with_capacity(text.len() + 3);
        if self.bom {
            b.extend_from_slice(BOM);
        }
        b.extend_from_slice(text.as_bytes());
        b
    }
}
