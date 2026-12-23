//! Actionable errors in the window (O-02; ADRs 0850, 0861–0865): Go to Suspect, its card,
//! the quick fixes of Ctrl+. and their preview.
//!
//! - **Evidence only.** What a suspect or fix says comes from `ide-suspect` (the compiler's
//!   and the runtime's own words, the source's structure, the index), Expert's code
//!   actions and the tools' fixes (C-22); every one is labelled certain or likely.
//! - **Lazy.** Nothing here runs when output, diagnostics or edits arrive: an analysis is
//!   made on a worker when the user asks (Go to Suspect, Ctrl+.), from a copy of the entry
//!   or the buffer.
//! - **Previewed.** A fix with edits opens [`preview::FixPreview`]; Apply edits each file's
//!   buffer as one editor edit (one undo step). Nothing is applied by itself.
//! - **Trust (G9).** Explanations and edit fixes show in any folder; a fix that runs a Mix
//!   task, and the helper's clause match, need a trusted folder.
//!
//! [`UiSources`] gives `ide-suspect` the project's files (the editors' unsaved text first),
//! the workspace index's modules and `mix.exs`'s dependencies. [`Offer`] is one fix as the
//! UI shows it, whoever proposed it.

pub mod card;
pub mod preview;

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ide_suspect::{Action, Command, Confidence, Label, Origin, QuickFix, Sources};

/// The project as `ide-suspect` reads it: unsaved buffers, then the disk; the index's
/// modules; `mix.exs`'s dependencies. Made on the UI thread from cheap copies, read on a
/// worker.
pub struct UiSources {
    root: PathBuf,
    unsaved: HashMap<PathBuf, Arc<str>>,
    index: Option<Arc<crate::windex::Published>>,
    read: RefCell<HashMap<String, Option<Arc<str>>>>,
}

impl UiSources {
    /// Sources over `root` with the editors' unsaved texts and the published index.
    pub fn new(
        root: PathBuf,
        unsaved: Vec<(PathBuf, Arc<str>)>,
        index: Option<Arc<crate::windex::Published>>,
    ) -> Self {
        Self {
            root,
            unsaved: unsaved.into_iter().collect(),
            index,
            read: RefCell::new(HashMap::new()),
        }
    }

    /// The project folder.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The file a printed path names: absolute, under the project, or under one of an
    /// umbrella's apps (`apps/*/lib/x.ex` prints as `lib/x.ex`).
    pub fn resolve(&self, file: &str) -> Option<PathBuf> {
        let file = file.strip_prefix("./").unwrap_or(file);
        let p = Path::new(file);
        let known = |p: &Path| self.unsaved.contains_key(p) || p.is_file();
        if p.is_absolute() {
            return known(p).then(|| p.to_path_buf());
        }
        let direct = self.root.join(p);
        if known(&direct) {
            return Some(direct);
        }
        let apps = std::fs::read_dir(self.root.join("apps")).ok()?;
        apps.filter_map(|e| e.ok())
            .map(|e| e.path().join(p))
            .find(|c| known(c))
    }

    /// The project-relative form of `path` (`/` separators), or the path itself.
    pub fn rel(&self, path: &Path) -> String {
        path.strip_prefix(&self.root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/")
    }
}

impl Sources for UiSources {
    fn read(&self, file: &str) -> Option<Arc<str>> {
        if let Some(hit) = self.read.borrow().get(file) {
            return hit.clone();
        }
        let text = self.resolve(file).and_then(|p| match self.unsaved.get(&p) {
            Some(t) => Some(t.clone()),
            None => std::fs::read_to_string(&p).ok().map(Arc::from),
        });
        self.read.borrow_mut().insert(file.to_owned(), text.clone());
        text
    }

    fn modules_named(&self, last: &str) -> Vec<String> {
        let Some(ix) = &self.index else {
            return Vec::new();
        };
        let t = &ix.table;
        let suffix = format!(".{last}");
        let mut out: Vec<String> = t
            .candidates()
            .iter()
            .filter(|c| c.kind.is_module() && !c.is_dependency)
            .map(|c| t.name(c.module))
            .filter(|m| *m == last || m.ends_with(&suffix))
            .map(str::to_owned)
            .collect();
        out.sort();
        out.dedup();
        out
    }

    fn module_file(&self, module: &str) -> Option<String> {
        let ix = self.index.as_ref()?;
        let t = &ix.table;
        let c = t.module(module).iter().find(|c| c.kind.is_module())?;
        Some(self.rel(&t.file(c.file).path))
    }

    fn deps(&self) -> Vec<(String, bool)> {
        let Some(mix) = self.read("mix.exs") else {
            return Vec::new();
        };
        mix_deps(&mix)
            .into_iter()
            .map(|d| {
                let fetched = self.root.join("deps").join(&d).is_dir();
                (d, fetched)
            })
            .collect()
    }
}

/// The dependency names `mix.exs` lists in its `deps` function (`{:jason, "~> 1.4"}`).
pub fn mix_deps(mix: &str) -> Vec<String> {
    let Some(at) = mix.find("defp deps").or_else(|| mix.find("def deps")) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in mix[at..].lines().skip(1) {
        let t = line.trim_start();
        if t.starts_with("end") && !t.starts_with("end_") {
            break;
        }
        if let Some(rest) = t.strip_prefix("{:") {
            let name: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            if !name.is_empty() {
                out.push(name);
            }
        }
    }
    out
}

/// One file's edits of a fix, against the text they were made on.
#[derive(Clone, Debug)]
pub struct FileEdit {
    /// The file.
    pub path: PathBuf,
    /// Shown as.
    pub rel: String,
    /// The text the edits refer to (Apply refuses if the buffer changed).
    pub before: Arc<str>,
    /// Byte ranges into `before` and their new text.
    pub edits: Vec<(Range<usize>, String)>,
}

impl FileEdit {
    /// `before` with the edits applied.
    pub fn after(&self) -> Option<String> {
        let mut sorted: Vec<&(Range<usize>, String)> = self.edits.iter().collect();
        sorted.sort_by_key(|(r, _)| (r.start, r.end));
        let mut out = String::with_capacity(self.before.len() + 64);
        let mut at = 0;
        for (r, t) in sorted {
            if r.start < at || r.end > self.before.len() {
                return None;
            }
            out.push_str(self.before.get(at..r.start)?);
            out.push_str(t);
            at = r.end;
        }
        out.push_str(self.before.get(at..)?);
        Some(out)
    }

    /// The first edit's 1-based line (where the preview opens).
    pub fn first_line(&self) -> u32 {
        let at = self.edits.iter().map(|(r, _)| r.start).min().unwrap_or(0);
        self.before[..at.min(self.before.len())]
            .matches('\n')
            .count() as u32
            + 1
    }
}

/// What choosing an offer does.
#[derive(Clone, Debug)]
pub enum OfferAction {
    /// Preview these edits, then apply them.
    Edits(Vec<FileEdit>),
    /// Run an IDE command.
    Command(Command),
    /// Go to a file's 1-based line.
    Open(PathBuf, u32),
}

/// One fix as the card, Ctrl+. and the preview show it.
#[derive(Clone, Debug)]
pub struct Offer {
    /// Its title ("Use `String.upcase/1`").
    pub title: String,
    /// Who proposed it: `compiler`, `runtime`, `Iridis`, `Expert`, `Credo`, …
    pub origin: &'static str,
    /// Certain or likely, and why (`None`: another tool's fix, which says nothing).
    pub label: Option<Label>,
    /// A quick fix (Ctrl+. lists those first) rather than a refactoring.
    pub quick: bool,
    /// What it does.
    pub action: OfferAction,
    /// Why it cannot run here ("Trust this folder to run Mix tasks").
    pub disabled: Option<String>,
}

impl Offer {
    /// The label's word, for the badge (`certain`, `likely`, or the origin).
    pub fn badge(&self) -> &'static str {
        match &self.label {
            Some(l) => l.confidence.word(),
            None => self.origin,
        }
    }

    /// `likely`: say why next to it.
    pub fn is_likely(&self) -> bool {
        self.label
            .as_ref()
            .is_some_and(|l| l.confidence == Confidence::Likely)
    }
}

/// The trust message of a fix that runs a Mix task.
pub const NEEDS_TRUST: &str = "Trust this folder to run Mix tasks";

/// One of `ide-suspect`'s fixes as an offer, its files resolved (`None` when a file is
/// gone or an edit no longer matches what it was made on).
pub fn offer_of(q: &QuickFix, src: &UiSources, trusted: bool) -> Option<Offer> {
    let action = match &q.action {
        Action::Edit(edits) => {
            let mut files: Vec<FileEdit> = Vec::new();
            for e in edits {
                let before = src.read(&e.file)?;
                if before.get(e.range.clone()) != Some(e.expect.as_str()) {
                    return None;
                }
                let path = src.resolve(&e.file)?;
                match files.iter_mut().find(|f| f.path == path) {
                    Some(f) => f.edits.push((e.range.clone(), e.text.clone())),
                    None => files.push(FileEdit {
                        rel: src.rel(&path),
                        path,
                        before,
                        edits: vec![(e.range.clone(), e.text.clone())],
                    }),
                }
            }
            OfferAction::Edits(files)
        }
        Action::Command(c) => OfferAction::Command(c.clone()),
        Action::Open(place) => OfferAction::Open(src.resolve(&place.file)?, place.line),
    };
    Some(Offer {
        title: q.title.clone(),
        origin: origin_word(q.origin),
        label: Some(q.label.clone()),
        quick: true,
        action,
        disabled: (q.needs_trust() && !trusted).then(|| NEEDS_TRUST.to_owned()),
    })
}

fn origin_word(o: Origin) -> &'static str {
    match o {
        Origin::Compiler => "compiler",
        Origin::Runtime => "runtime",
        Origin::Iridis => "Iridis",
        Origin::Expert => "Expert",
        Origin::Tool(t) => t,
    }
}

/// Byte offset of a (line, byte column) position in `text`, clamped to the line.
pub fn offset_of(text: &str, line: u32, col: u32) -> Option<usize> {
    let mut start = 0;
    for _ in 0..line {
        start += text[start..].find('\n')? + 1;
    }
    let end = text[start..].find('\n').map_or(text.len(), |i| start + i);
    let at = (start + col as usize).min(end);
    text.is_char_boundary(at).then_some(at)
}

/// Expert's code action as an offer: edits as byte ranges into each file's text (`text`
/// gives the buffer or the disk). `None` for an action without edits (a server command:
/// this client runs none) or whose file cannot be read.
pub fn offer_of_code_action(
    a: &ide_lsp::CodeAction,
    text: &dyn Fn(&Path) -> Option<Arc<str>>,
    root: &Path,
) -> Option<Offer> {
    if a.edits.is_empty() {
        return None;
    }
    let mut files = Vec::new();
    for f in &a.edits {
        let before = text(&f.path)?;
        let mut edits = Vec::new();
        for e in &f.edits {
            let s = offset_of(&before, e.range.start.line, e.range.start.col)?;
            let t = offset_of(&before, e.range.end.line, e.range.end.col)?.max(s);
            edits.push((s..t, e.new_text.clone()));
        }
        files.push(FileEdit {
            rel: f
                .path
                .strip_prefix(root)
                .unwrap_or(&f.path)
                .to_string_lossy()
                .replace('\\', "/"),
            path: f.path.clone(),
            before,
            edits,
        });
    }
    Some(Offer {
        title: a.title.clone(),
        origin: "Expert",
        label: None,
        quick: a.is_quickfix(),
        action: OfferAction::Edits(files),
        disabled: a.disabled.clone(),
    })
}

/// A one-line fix (N-01's records, the tools' fixes on Problems; ADR 0694) on `line` of
/// `path` as an offer.
pub fn offer_of_line_fix(
    fix: &ide_mix::explain::Fix,
    path: &Path,
    rel: String,
    text: &Arc<str>,
    line: Range<usize>,
    origin: &'static str,
) -> Option<Offer> {
    let line_text = text.get(line.clone())?;
    let at = fix.locate(line_text)?;
    Some(Offer {
        title: fix.label.clone(),
        origin,
        label: (origin == "N-01")
            .then(|| Label::likely("a common fix for this message, on this line".to_owned())),
        quick: true,
        action: OfferAction::Edits(vec![FileEdit {
            path: path.to_path_buf(),
            rel,
            before: text.clone(),
            edits: vec![(
                line.start + at.start..line.start + at.end,
                fix.replace.clone(),
            )],
        }]),
        disabled: None,
    })
}

/// Drops offers with the same edits as an earlier one (Expert and the compiler often
/// propose the same rename), keeping the first.
pub fn dedup(offers: &mut Vec<Offer>) {
    dedup_by(offers, |o| o);
}

/// [`dedup`] over items that hold an offer.
pub fn dedup_by<T>(items: &mut Vec<T>, offer: impl Fn(&T) -> &Offer) {
    let mut seen: Vec<Vec<(PathBuf, Range<usize>, String)>> = Vec::new();
    items.retain(|it| {
        let o = offer(it);
        let OfferAction::Edits(files) = &o.action else {
            return true;
        };
        let key: Vec<_> = files
            .iter()
            .flat_map(|f| {
                f.edits
                    .iter()
                    .map(|(r, t)| (f.path.clone(), r.clone(), t.clone()))
            })
            .collect();
        if seen.contains(&key) {
            return false;
        }
        seen.push(key);
        true
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mix_deps_reads_the_deps_function() {
        let mix = "defmodule X.MixProject do\n  defp deps do\n    [\n      {:jason, \"~> 1.4\"},\n      {:phoenix_live_view, \"~> 1.0\", only: :dev}\n    ]\n  end\n\n  defp aliases, do: [{:x, 1}]\nend\n";
        assert_eq!(mix_deps(mix), vec!["jason", "phoenix_live_view"]);
    }

    #[test]
    fn offsets_and_after() {
        let t = "ab\ncdé\n";
        assert_eq!(offset_of(t, 1, 2), Some(5));
        assert_eq!(offset_of(t, 1, 99), Some(7), "clamped to the line");
        let f = FileEdit {
            path: PathBuf::from("/p/x.ex"),
            rel: "x.ex".into(),
            before: Arc::from(t),
            edits: vec![(3..4, "C".into()), (0..0, "# ".into())],
        };
        assert_eq!(f.after().as_deref(), Some("# ab\nCdé\n"));
        assert_eq!(f.first_line(), 1);
    }

    #[test]
    fn dedup_keeps_the_first_of_equal_edits() {
        let fe = |t: &str| FileEdit {
            path: PathBuf::from("/p/x.ex"),
            rel: "x.ex".into(),
            before: Arc::from("abc"),
            edits: vec![(0..1, t.into())],
        };
        let o = |title: &str, t: &str, origin| Offer {
            title: title.into(),
            origin,
            label: None,
            quick: true,
            action: OfferAction::Edits(vec![fe(t)]),
            disabled: None,
        };
        let mut v = vec![
            o("a", "_", "compiler"),
            o("b", "_", "Expert"),
            o("c", "z", "Expert"),
        ];
        dedup(&mut v);
        assert_eq!(
            v.iter().map(|o| o.title.as_str()).collect::<Vec<_>>(),
            ["a", "c"]
        );
    }
}
