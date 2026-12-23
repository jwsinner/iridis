//! [`Output`]: the lines of one output stream and its entries, recognised incrementally
//! one line at a time (O-01; ADRs 0791–0793, 0796–0798).
//!
//! [`Output::push_line`] keeps the line (the raw text, bounded like the console) and
//! either continues the open entry or starts a new one. Grouping happens as entries
//! start: a line with a known `request_id` joins its request, a supervisor report joins
//! the crash card of its child, a compile error joins the first error of its compile run.
//! Repeats collapse into the entry before them when the repeat ends. In an instrumented
//! run, [`Output::push_record`] gives the helper's Logger records: a record that arrives
//! before its lines fixes the entry's boundaries; one that arrives after refines the
//! entry it matches in place.
//!
//! Cost: a line is parsed once, with no allocation beyond the kept text and, for frames,
//! the parsed frame; a line never rescans earlier ones (repeat checks compare two entries).

use std::collections::{HashMap, VecDeque};
use std::hash::{Hash as _, Hasher as _};

use crate::entry::*;
use crate::frames::{self, Classifier, Side};
use crate::handler::Record;
use crate::line;

/// Bytes of text kept (the console's [`LOG_CAP`](../../ide_ui) is the same 4 MiB).
pub const TEXT_CAP: usize = 4 << 20;
/// Request IDs remembered for grouping.
const REQUESTS_KEPT: usize = 512;
/// Handler records waiting for their lines.
const PENDING_KEPT: usize = 4096;
/// How many entries a late record looks through, from the one after the last match.
const LATE_WINDOW: usize = 512;
/// How far back a supervisor report looks for its crash card (entries).
const CARD_WINDOW: usize = 64;
/// Queries in one request needed for the N+1 hint.
pub const N_PLUS_ONE: u32 = 3;

/// A "since last save" marker: entries from `from` on are new.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Marker {
    /// The first entry after the marker.
    pub from: EntryId,
    /// Why: `Recompiled` (a compile run started), `Saved`.
    pub label: &'static str,
    /// Time of day (ms) of the entry that set it, when printed.
    pub time: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Blank,
    Text,
    Log,
    /// A Logger exception, crash or supervisor report: until the next header, or col-0
    /// text after its stack and a blank line.
    LogReport,
    /// A bare `** (…)` at column 0 (an uncaught exception on stderr).
    Exception,
    Compile,
    CompileBlock,
    Test,
}

#[derive(Clone, Copy, Debug)]
struct Open {
    mode: Mode,
    saw_frames: bool,
    blank_after_frames: bool,
    /// Still reading the exception's message (before its first frame or section).
    in_message: bool,
    /// After `Client … is alive`: frames are the client's.
    stack: u8,
    box_done: bool,
    /// Lines the handler record says still belong to this entry.
    forced: u32,
    /// In an ExUnit block: after `stacktrace:`.
    in_stack: bool,
}

impl Open {
    fn new(mode: Mode) -> Open {
        Open {
            mode,
            saw_frames: false,
            blank_after_frames: false,
            in_message: true,
            stack: 0,
            box_done: false,
            forced: 0,
            in_stack: false,
        }
    }
}

#[derive(Debug, Default)]
struct CompileRun {
    first_error: Option<EntryId>,
}

/// Counters for tests and the perf driver.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// Lines pushed in all.
    pub lines: u64,
    /// Entries started.
    pub entries: u64,
    /// Handler records matched before their lines (exact boundaries).
    pub records_first: u64,
    /// Handler records matched after their lines (refined in place).
    pub records_late: u64,
    /// Late records whose line count differed from the recognised entry.
    pub records_mismatched: u64,
    /// Records never matched (dropped).
    pub records_dropped: u64,
}

/// See the module docs.
#[derive(Debug)]
pub struct Output {
    text: String,
    starts: Vec<u32>,
    /// Absolute index of `starts[0]`.
    base_line: u64,
    entries: VecDeque<Entry>,
    /// Id of `entries[0]`.
    base_id: u32,
    next_id: u32,
    open: Option<Open>,
    classifier: Classifier,
    requests: HashMap<Box<str>, EntryId>,
    request_order: VecDeque<Box<str>>,
    compile: Option<CompileRun>,
    warnings: HashMap<(String, u32, u32, u64), EntryId>,
    markers: Vec<Marker>,
    pending: VecDeque<Record>,
    /// Late records are looked for from this entry on (records come in order).
    late_from: u32,
    /// Bumped whenever a kept entry changed in a way that moves rows (hidden, grouped
    /// after being shown, removed by the cap).
    pub layout_version: u64,
    /// Bumped on every change.
    pub version: u64,
    stats: Stats,
    cap: usize,
}

impl Default for Output {
    fn default() -> Self {
        Output::new(Classifier::with_apps(&[]))
    }
}

impl Output {
    /// An empty output whose frames are classified by `classifier`.
    pub fn new(classifier: Classifier) -> Output {
        Output {
            text: String::new(),
            starts: Vec::new(),
            base_line: 0,
            entries: VecDeque::new(),
            base_id: 0,
            next_id: 0,
            open: None,
            classifier,
            requests: HashMap::new(),
            request_order: VecDeque::new(),
            compile: None,
            warnings: HashMap::new(),
            markers: Vec::new(),
            pending: VecDeque::new(),
            late_from: 0,
            layout_version: 0,
            version: 0,
            stats: Stats::default(),
            cap: TEXT_CAP,
        }
    }

    /// The same with a smaller text bound (tests).
    pub fn with_cap(mut self, cap: usize) -> Output {
        self.cap = cap.max(1024);
        self
    }

    /// Recognises a whole text (pasted, a test's log, a finished job): its clean lines.
    pub fn from_text(text: &str, classifier: Classifier) -> Output {
        let mut o = Output::new(classifier);
        for l in crate::clean::lines(text.as_bytes()) {
            o.push_line(&l);
        }
        o.finish();
        o
    }

    /// Counters.
    pub fn stats(&self) -> Stats {
        self.stats
    }

    /// The classifier (the project's applications).
    pub fn classifier(&self) -> &Classifier {
        &self.classifier
    }

    // ---- lines ---------------------------------------------------------------------

    /// Absolute index of the first kept line.
    pub fn first_line(&self) -> u64 {
        self.base_line
    }

    /// Absolute index after the last line.
    pub fn end_line(&self) -> u64 {
        self.base_line + self.starts.len() as u64
    }

    /// Line `abs` (absolute), or `""` when not kept.
    pub fn line(&self, abs: u64) -> &str {
        if abs < self.base_line {
            return "";
        }
        let i = (abs - self.base_line) as usize;
        let Some(&a) = self.starts.get(i) else {
            return "";
        };
        let b = self
            .starts
            .get(i + 1)
            .map_or(self.text.len().saturating_sub(1), |&e| e as usize - 1);
        &self.text[a as usize..b.max(a as usize)]
    }

    /// An entry's lines joined by `\n` (raw).
    pub fn entry_text(&self, e: &Entry) -> String {
        let mut s = String::new();
        for l in e.lines.clone() {
            if l > e.lines.start {
                s.push('\n');
            }
            s.push_str(self.line(l));
        }
        s
    }

    /// Line `offset` of entry `e`.
    pub fn entry_line<'a>(&'a self, e: &Entry, offset: u32) -> &'a str {
        self.line(e.lines.start + u64::from(offset))
    }

    // ---- entries -------------------------------------------------------------------

    /// Entries kept, in order.
    pub fn entries(&self) -> impl DoubleEndedIterator<Item = &Entry> + ExactSizeIterator {
        self.entries.iter()
    }

    /// Number of entries kept.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// No entries.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The entry with `id`, if kept.
    pub fn get(&self, id: EntryId) -> Option<&Entry> {
        let i = id.0.checked_sub(self.base_id)? as usize;
        self.entries.get(i)
    }

    fn get_mut(&mut self, id: EntryId) -> Option<&mut Entry> {
        let i = id.0.checked_sub(self.base_id)? as usize;
        self.entries.get_mut(i)
    }

    /// Index of `id` in [`entries`](Self::entries).
    pub fn index_of(&self, id: EntryId) -> Option<usize> {
        let i = id.0.checked_sub(self.base_id)? as usize;
        (i < self.entries.len()).then_some(i)
    }

    /// The entry at index `i`.
    pub fn at(&self, i: usize) -> Option<&Entry> {
        self.entries.get(i)
    }

    /// The id the next entry will get.
    pub fn next_id(&self) -> EntryId {
        EntryId(self.next_id)
    }

    /// The markers, oldest first.
    pub fn markers(&self) -> &[Marker] {
        &self.markers
    }

    /// Marks "since last save" before the next entry (a save in the editor).
    pub fn mark(&mut self, label: &'static str) {
        let from = EntryId(self.next_id);
        if self.markers.last().is_some_and(|m| m.from == from) {
            return;
        }
        self.markers.push(Marker {
            from,
            label,
            time: None,
        });
        self.version += 1;
    }

    /// The last line is complete: closes the open entry (a finished job, pasted text).
    pub fn finish(&mut self) {
        self.close_open();
        self.version += 1;
    }

    // ---- input ---------------------------------------------------------------------

    fn keep_line(&mut self, line: &str) -> u64 {
        let abs = self.end_line();
        self.starts.push(self.text.len() as u32);
        self.text.push_str(line);
        self.text.push('\n');
        if self.text.len() > self.cap {
            self.trim();
        }
        abs
    }

    /// Drops the oldest half of the text at an entry boundary, with its entries.
    fn trim(&mut self) {
        let half = (self.text.len() / 2) as u32;
        let k = self.starts.partition_point(|&s| s < half);
        let mut cut_abs = self.base_line + k as u64;
        // At an entry boundary (never inside the open entry).
        let keep_from = self.entries.iter().position(|e| e.lines.start >= cut_abs);
        let n_drop = match keep_from {
            Some(i) => {
                cut_abs = self.entries[i].lines.start;
                i
            }
            None => {
                // One entry spans the half: drop nothing but text before it.
                match self.entries.back() {
                    Some(e) if e.lines.start > self.base_line => {
                        cut_abs = e.lines.start;
                        self.entries.len() - 1
                    }
                    _ => return,
                }
            }
        };
        let k = (cut_abs - self.base_line) as usize;
        if k == 0 || k >= self.starts.len() {
            return;
        }
        let cut = self.starts[k];
        self.text.drain(..cut as usize);
        self.starts.drain(..k);
        for s in &mut self.starts {
            *s -= cut;
        }
        self.base_line = cut_abs;
        self.entries.drain(..n_drop);
        self.base_id += n_drop as u32;
        let base = EntryId(self.base_id);
        self.requests.retain(|_, v| *v >= base);
        self.warnings.retain(|_, v| *v >= base);
        self.markers.retain(|m| m.from >= base);
        if self
            .compile
            .as_ref()
            .and_then(|c| c.first_error)
            .is_some_and(|f| f < base)
        {
            self.compile = None;
        }
        for e in &mut self.entries {
            if e.parent.is_some_and(|p| p < base) {
                e.parent = None;
            }
        }
        self.layout_version += 1;
    }

    /// Appends one clean line (no line break) and recognises it.
    pub fn push_line(&mut self, line: &str) {
        self.stats.lines += 1;
        self.version += 1;
        let abs = self.keep_line(line);
        // A handler record said this line still belongs to the open entry.
        if let Some(o) = self.open
            && o.forced > 0
        {
            self.continue_open(abs, line);
            if let Some(o) = self.open.as_mut() {
                o.forced = o.forced.saturating_sub(1);
            }
            return;
        }
        if let Some(h) = line::header(line) {
            self.close_open();
            self.start_logger(abs, line, h);
            return;
        }
        if let Some(o) = self.open
            && self.continues(&o, line)
        {
            self.continue_open(abs, line);
            return;
        }
        self.close_open();
        self.start_plain(abs, line);
    }

    fn continues(&self, o: &Open, l: &str) -> bool {
        if line::is_blank(l) {
            return true;
        }
        if o.mode == Mode::Blank {
            return false;
        }
        let inner = o.mode == Mode::Test && line::indent(l) >= 5
            || o.mode == Mode::CompileBlock && line::indent(l) > 0;
        if line::is_strong_start(l) && !inner {
            return false;
        }
        let ind = line::indent(l);
        match o.mode {
            Mode::Blank => false,
            Mode::Log => true,
            Mode::LogReport => !(o.blank_after_frames && ind == 0),
            Mode::Exception => ind > 0 || !o.saw_frames && !o.blank_after_frames,
            Mode::Text => ind > 0,
            Mode::Compile => !o.box_done && (line::is_box(l) || ind >= 2),
            Mode::CompileBlock => ind > 0 || line::exception(l).is_some(),
            Mode::Test => ind >= 5,
        }
    }

    fn new_entry(&mut self, abs: u64, kind: Kind) -> EntryId {
        let id = EntryId(self.next_id);
        self.next_id += 1;
        self.stats.entries += 1;
        self.entries.push_back(Entry::new(id, abs, kind));
        id
    }

    fn last_mut(&mut self) -> &mut Entry {
        self.entries.back_mut().expect("an open entry exists")
    }

    fn start_plain(&mut self, abs: u64, l: &str) {
        if line::is_blank(l) {
            self.new_entry(abs, Kind::Blank);
            self.open = Some(Open::new(Mode::Blank));
            return;
        }
        if line::is_compiling(l) {
            let id = self.new_entry(abs, Kind::CompileStart);
            self.last_mut().headline = l.to_owned();
            self.compile = Some(CompileRun::default());
            self.markers.push(Marker {
                from: id,
                label: "Recompiled",
                time: None,
            });
            self.open = Some(Open::new(Mode::Text));
            return;
        }
        if let Some(file) = line::compilation_error_file(l) {
            let file = file.to_owned();
            let id = self.new_entry(abs, Kind::Compile);
            let e = self.last_mut();
            e.level = Some(Level::Error);
            e.headline = format!("Compilation error in {file}");
            e.error = Some(Box::new(ErrorInfo {
                module: "CompileError".into(),
                message: String::new(),
                location: Some((file, 0, None)),
                diagnostic: true,
            }));
            e.compile = Some(Box::new(CompileInfo {
                error: true,
                cascade: Vec::new(),
                likely_cause: false,
            }));
            self.join_cascade(id);
            self.open = Some(Open::new(Mode::CompileBlock));
            return;
        }
        if let Some((error, msg)) = line::diagnostic(l) {
            let id = self.new_entry(abs, Kind::Compile);
            let e = self.last_mut();
            e.level = Some(if error { Level::Error } else { Level::Warning });
            e.headline = crate::mask::mask_text(&l[msg..]).into_owned();
            e.msg_start = msg as u32;
            e.error = Some(Box::new(ErrorInfo {
                module: if error { "error" } else { "warning" }.into(),
                message: l[msg..].to_owned(),
                location: None,
                diagnostic: true,
            }));
            e.compile = Some(Box::new(CompileInfo {
                error,
                cascade: Vec::new(),
                likely_cause: false,
            }));
            if error {
                self.join_cascade(id);
            }
            self.open = Some(Open::new(Mode::Compile));
            return;
        }
        if line::is_test_failure(l) {
            self.compile = None;
            self.new_entry(abs, Kind::TestFailure);
            let t = l.trim_start();
            let name = t.split_once(") ").map_or(t, |(_, r)| r);
            self.last_mut().headline = crate::mask::mask_text(name).into_owned();
            self.open = Some(Open::new(Mode::Test));
            return;
        }
        if let Some((module, msg)) = line::exception(l)
            && line::indent(l) == 0
        {
            let module = module.to_owned();
            self.new_entry(abs, Kind::Exception);
            let e = self.last_mut();
            e.level = Some(Level::Error);
            e.headline = crate::mask::mask_text(l).into_owned();
            e.error = Some(Box::new(ErrorInfo {
                module,
                message: l[msg..].to_owned(),
                location: None,
                diagnostic: false,
            }));
            self.open = Some(Open::new(Mode::Exception));
            return;
        }
        if l.starts_with("Running ExUnit") {
            self.compile = None;
        }
        self.new_entry(abs, Kind::Text);
        self.last_mut().headline = crate::mask::mask_text(l).into_owned();
        self.open = Some(Open::new(Mode::Text));
    }

    /// A compile error joins the first error of its compile run (the likely cause).
    fn join_cascade(&mut self, id: EntryId) {
        let Some(run) = self.compile.as_mut() else {
            return;
        };
        match run.first_error {
            None => run.first_error = Some(id),
            Some(first) if first != id => {
                if let Some(f) = self.get_mut(first)
                    && let Some(c) = f.compile.as_mut()
                {
                    c.cascade.push(id);
                    c.likely_cause = true;
                    self.last_mut().parent = Some(first);
                }
            }
            _ => {}
        }
    }

    fn start_logger(&mut self, abs: u64, l: &str, h: line::Header) {
        self.compile = None;
        let msg = &l[h.msg..];
        let rid = h.request_id(l).map(Box::<str>::from);
        let (kind, mode) = logger_kind(msg);
        let id = self.new_entry(abs, kind);
        let record = self.match_pending(l);
        {
            let e = self.last_mut();
            e.level = Some(h.level);
            e.time = h.time;
            e.msg_start = h.msg as u32;
            e.request_id = rid;
            e.headline = crate::mask::mask_text(msg).into_owned();
        }
        let mut open = Open::new(mode);
        if let Some(r) = record {
            open.forced = r.lines.saturating_sub(1);
            self.stats.records_first += 1;
            self.apply_record(id, r);
        }
        self.open = Some(open);
        self.read_logger_message(id, msg);
        self.group(id);
    }

    /// Facts of the first line's message.
    fn read_logger_message(&mut self, id: EntryId, msg: &str) {
        let Some(e) = self.get_mut(id) else { return };
        match e.kind {
            Kind::Exception => {
                if let Some((module, at)) = line::exception(msg) {
                    e.error = Some(Box::new(ErrorInfo {
                        module: module.to_owned(),
                        message: msg[at..].to_owned(),
                        location: None,
                        diagnostic: false,
                    }));
                }
            }
            Kind::Crash => {
                let (behaviour, process) = crash_subject(msg);
                e.crash = Some(Box::new(CrashInfo {
                    behaviour: behaviour.to_owned(),
                    process: process.to_owned(),
                    ..CrashInfo::default()
                }));
                if let Some(o) = self.open.as_mut() {
                    o.in_message = false;
                }
            }
            Kind::Supervisor => {
                if let Some(s) = supervisor_subject(msg) {
                    e.supervisor = Some(Box::new(s));
                }
                if let Some(o) = self.open.as_mut() {
                    o.in_message = false;
                }
            }
            Kind::Query => {
                e.query = Some(Box::new(query_head(msg)));
            }
            Kind::Request => {
                if let Some((verb, path)) = line::request_line(msg) {
                    e.request = Some(Box::new(RequestInfo {
                        verb: verb.to_owned(),
                        path: path.to_owned(),
                        ..RequestInfo::default()
                    }));
                }
            }
            _ => {}
        }
    }

    /// Joins a request, a crash card; starts a request group.
    fn group(&mut self, id: EntryId) {
        let Some(e) = self.get(id) else { return };
        let kind = e.kind;
        if let Some(rid) = e.request_id.clone() {
            match self.requests.get(&rid).copied() {
                Some(head) if head != id && self.get(head).is_some() => {
                    let level = e.level;
                    self.get_mut(id).expect("kept").parent = Some(head);
                    let h = self.get_mut(head).expect("kept");
                    if let Some(r) = h.request.as_mut() {
                        r.children.push(id);
                        match kind {
                            Kind::Processing => r.processing = Some(id),
                            Kind::Exception | Kind::Crash => r.error = Some(id),
                            _ if level.is_some_and(|l| l >= Level::Error) && r.error.is_none() => {
                                r.error = Some(id)
                            }
                            _ => {}
                        }
                    }
                    return;
                }
                _ if kind == Kind::Request => {
                    self.requests.insert(rid.clone(), id);
                    self.request_order.push_back(rid);
                    if self.request_order.len() > REQUESTS_KEPT
                        && let Some(old) = self.request_order.pop_front()
                        && self.requests.get(&old).is_some_and(|v| *v != id)
                    {
                        self.requests.remove(&old);
                    }
                }
                _ => {}
            }
        }
        if kind == Kind::Supervisor {
            let child = self
                .get(id)
                .and_then(|e| e.supervisor.as_ref())
                .map(|s| s.child.clone());
            if let Some(child) = child {
                self.attach_to_card(id, &child);
            }
        }
        if kind == Kind::Crash {
            let process = self
                .get(id)
                .and_then(|e| e.crash.as_ref())
                .map(|c| (c.process.clone(), c.behaviour.clone()));
            if let Some((p, behaviour)) = process {
                // A SASL crash report ("Process X (#PID) terminating") belongs to the card
                // of the crash just before it.
                if behaviour == "Process" && self.attach_to_card(id, &p) {
                    return;
                }
                let before = self
                    .entries
                    .iter()
                    .rev()
                    .skip(1)
                    .filter(|e| {
                        e.kind == Kind::Crash
                            && e.parent.is_none()
                            && e.crash.as_ref().is_some_and(|c| c.process == p)
                    })
                    .count() as u32;
                if let Some(c) = self.get_mut(id).and_then(|e| e.crash.as_mut()) {
                    c.restarts = before;
                }
            }
        }
    }

    /// Attaches report `id` to the newest crash card of `process` nearby.
    fn attach_to_card(&mut self, id: EntryId, process: &str) -> bool {
        let card = self
            .entries
            .iter()
            .rev()
            .skip(1)
            .take(CARD_WINDOW)
            .find(|e| {
                e.kind == Kind::Crash
                    && e.parent.is_none()
                    && e.crash
                        .as_ref()
                        .is_some_and(|c| c.process == process && c.behaviour != "Process")
            })
            .map(|e| e.id);
        let Some(card) = card else { return false };
        if let Some(e) = self.get_mut(id) {
            e.parent = Some(card);
        }
        if let Some(c) = self.get_mut(card) {
            c.attached.push(id);
        }
        true
    }

    fn continue_open(&mut self, abs: u64, l: &str) {
        let Some(mut o) = self.open else { return };
        let e = self.entries.back_mut().expect("open entry");
        e.lines.end = abs + 1;
        let offset = (abs - e.lines.start) as u32;
        let blank = line::is_blank(l);
        if blank {
            if o.saw_frames {
                o.blank_after_frames = true;
            }
            self.open = Some(o);
            return;
        }
        match o.mode {
            Mode::LogReport | Mode::Exception | Mode::Log => {
                if let Some(f) = frames::parse(l) {
                    let side = self.classifier.side(&f);
                    o.saw_frames = true;
                    o.in_message = false;
                    let e = self.entries.back_mut().expect("open entry");
                    e.frames.push(FrameAt {
                        offset,
                        frame: f,
                        side,
                        stack: o.stack,
                    });
                } else {
                    let e = self.entries.back_mut().expect("open entry");
                    read_report_line(e, &mut o, offset, l);
                }
            }
            Mode::Compile | Mode::CompileBlock => {
                let e = self.entries.back_mut().expect("open entry");
                if let Some(loc) = line::box_location(l) {
                    o.box_done = o.mode == Mode::Compile;
                    if let Some(err) = e.error.as_mut()
                        && err.location.as_ref().is_none_or(|x| x.1 == 0)
                    {
                        err.location = Some(loc);
                    }
                } else if let Some((module, at)) = line::exception(l) {
                    if let Some(err) = e.error.as_mut() {
                        err.module = module.to_owned();
                        err.message = l[at..].to_owned();
                        if let Some(rest) = l[at..].split(" on ").nth(1)
                            && let Some(loc) = line::location(rest)
                        {
                            err.location = Some(loc);
                        }
                    }
                    e.headline = crate::mask::mask_text(l.trim_start()).into_owned();
                } else if let Some(f) = frames::parse(l).filter(|_| !line::is_box(l)) {
                    let side = self.classifier.side(&f);
                    e.frames.push(FrameAt {
                        offset,
                        frame: f,
                        side,
                        stack: 0,
                    });
                } else if o.mode == Mode::Compile && !line::is_box(l) {
                    // The old format's location line: `  lib/x.ex:5: Mod.fun/1`.
                    if let Some(loc) = line::location(l.trim_start())
                        && let Some(err) = e.error.as_mut()
                        && err.location.is_none()
                    {
                        err.location = Some(loc);
                    }
                }
            }
            Mode::Test => {
                let e = self.entries.back_mut().expect("open entry");
                let t = l.trim_start();
                if t == "stacktrace:" {
                    o.in_stack = true;
                } else if o.in_stack
                    && let Some(f) = frames::parse(l)
                {
                    let side = self.classifier.side(&f);
                    let e = self.entries.back_mut().expect("open entry");
                    e.frames.push(FrameAt {
                        offset,
                        frame: f,
                        side,
                        stack: 0,
                    });
                } else {
                    o.in_stack = false;
                    if e.error.is_none() {
                        if let Some((module, at)) = line::exception(l) {
                            e.error = Some(Box::new(ErrorInfo {
                                module: module.to_owned(),
                                message: l[at..].to_owned(),
                                location: None,
                                diagnostic: false,
                            }));
                        } else if t.starts_with("Assertion with ")
                            || t.starts_with("Expected ")
                            || t.starts_with("match (=) failed")
                        {
                            e.error = Some(Box::new(ErrorInfo {
                                module: "ExUnit.AssertionError".into(),
                                message: t.to_owned(),
                                location: None,
                                diagnostic: false,
                            }));
                        } else if offset == 1
                            && let Some(loc) = line::location(t)
                        {
                            e.error = Some(Box::new(ErrorInfo {
                                module: String::new(),
                                message: String::new(),
                                location: Some(loc),
                                diagnostic: false,
                            }));
                        }
                    } else if let Some(err) = e.error.as_mut()
                        && err.module.is_empty()
                    {
                        if let Some((module, at)) = line::exception(l) {
                            err.module = module.to_owned();
                            err.message = l[at..].to_owned();
                        } else if t.starts_with("Assertion with ") || t.starts_with("Expected ") {
                            err.module = "ExUnit.AssertionError".into();
                            err.message = t.to_owned();
                        }
                    }
                }
            }
            Mode::Text | Mode::Blank => {}
        }
        self.open = Some(o);
    }

    /// Ends the open entry: compile facts, repeats, query and request aggregates.
    fn close_open(&mut self) {
        let Some(_o) = self.open.take() else { return };
        let Some(id) = self.entries.back().map(|e| e.id) else {
            return;
        };
        let kind = self.get(id).map(|e| e.kind);
        match kind {
            Some(Kind::Compile) => {
                let text = self.get(id).map(|e| self.entry_text(e)).unwrap_or_default();
                let mut key = None;
                if let Some(e) = self.get_mut(id)
                    && let Some(err) = e.error.as_mut()
                {
                    err.message = bounded(text, 4096);
                    if let Some((f, l, c)) = &err.location
                        && e.compile.as_ref().is_some_and(|c| !c.error)
                    {
                        key = Some((f.clone(), *l, c.unwrap_or(0), hash_str(&e.headline)));
                    }
                }
                if let Some(k) = key {
                    self.dedup_warning(id, k);
                }
            }
            Some(Kind::Query) => self.close_query(id),
            Some(Kind::Response) => self.close_response(id),
            _ => {}
        }
        self.collapse_repeat(id);
    }

    fn close_query(&mut self, id: EntryId) {
        let Some(e) = self.get(id) else { return };
        let (Some(q), Some(rid)) = (e.query.as_ref(), e.parent) else {
            return;
        };
        let (db, key) = (q.db_ms, q.key);
        // Same SQL earlier in the request?
        let Some(head) = self.get(rid) else { return };
        let Some(r) = head.request.as_ref() else {
            return;
        };
        let mut same = 1;
        let mut first = id;
        for c in &r.children {
            if *c == id {
                continue;
            }
            if let Some(q2) = self.get(*c).and_then(|x| x.query.as_ref())
                && q2.key == key
            {
                same += 1;
                if *c < first {
                    first = *c;
                }
            }
        }
        if let Some(r) = self.get_mut(rid).and_then(|h| h.request.as_mut()) {
            r.queries += 1;
            r.db_ms += db;
            if same > 1 && r.repeated.is_none_or(|(n, _)| same > n) {
                r.repeated = Some((same, first));
            }
        }
    }

    fn close_response(&mut self, id: EntryId) {
        let Some(e) = self.get(id) else { return };
        let Some(head) = e.parent else { return };
        let msg = &self.line(e.lines.start)[e.msg_start as usize..];
        let Some((status, dur)) = line::response_line(msg) else {
            return;
        };
        let dur = dur.to_owned();
        if let Some(r) = self.get_mut(head).and_then(|h| h.request.as_mut()) {
            r.status = Some(status);
            r.duration = Some(dur);
        }
    }

    /// A warning printed again by a later compile: the earlier one is folded into it.
    fn dedup_warning(&mut self, id: EntryId, key: (String, u32, u32, u64)) {
        if let Some(prev) = self.warnings.insert(key, id)
            && prev != id
            && let Some(p) = self.get_mut(prev)
            && !p.hidden
        {
            p.hidden = true;
            let (rep, first) = (p.repeat, p.time);
            self.layout_version += 1;
            if let Some(e) = self.get_mut(id) {
                e.repeat += rep;
                if e.last_time.is_none() {
                    e.last_time = e.time;
                    e.time = first.or(e.time);
                }
            }
        }
    }

    /// Identical to the top-level entry before it: folded into that one with a count.
    fn collapse_repeat(&mut self, id: EntryId) {
        let Some(i) = self.index_of(id) else { return };
        if i == 0 {
            return;
        }
        let e = &self.entries[i];
        if e.parent.is_some()
            || e.hidden
            || matches!(e.kind, Kind::Blank | Kind::Request | Kind::CompileStart)
        {
            return;
        }
        let Some(p) = self
            .entries
            .range(..i)
            .rev()
            .find(|p| p.parent.is_none() && !p.hidden && p.kind != Kind::Blank)
        else {
            return;
        };
        if p.kind != e.kind || p.level != e.level || p.request.is_some() {
            return;
        }
        // Compare without trailing blank lines.
        let body = |x: &Entry| {
            let mut end = x.lines.end;
            while end > x.lines.start + 1 && line::is_blank(self.line(end - 1)) {
                end -= 1;
            }
            x.lines.start..end
        };
        let (pb, eb) = (body(p), body(e));
        if pb.end - pb.start != eb.end - eb.start {
            return;
        }
        let first_eq = self.line(pb.start).get(p.msg_start as usize..)
            == self.line(eb.start).get(e.msg_start as usize..);
        if !first_eq {
            return;
        }
        for k in 1..(pb.end - pb.start) {
            if self.line(pb.start + k) != self.line(eb.start + k) {
                return;
            }
        }
        let pid = p.id;
        let t = e.time;
        let rep = e.repeat;
        if let Some(e) = self.get_mut(id) {
            e.hidden = true;
            e.parent = Some(pid);
        }
        if let Some(p) = self.get_mut(pid) {
            p.repeat += rep;
            p.last_time = t.or(p.last_time);
        }
        self.layout_version += 1;
    }

    // ---- handler records -------------------------------------------------------------

    /// A record from the helper's Logger handler (instrumented runs; ADR 0798).
    pub fn push_record(&mut self, r: Record) {
        self.version += 1;
        // Its entry may already be here (the console's pipe was faster).
        // Records come in the order they were logged: look forward from the last match.
        let start =
            self.index_of(EntryId(self.late_from))
                .unwrap_or(if self.late_from < self.base_id {
                    0
                } else {
                    self.entries.len()
                });
        let late = self
            .entries
            .iter()
            .skip(start)
            .take(LATE_WINDOW)
            .find(|e| {
                e.source == Source::Text && e.level.is_some() && self.line(e.lines.start) == r.first
            })
            .map(|e| (e.id, e.line_count(), e.id.0 + 1 == self.next_id));
        if let Some((id, n, is_open)) = late {
            self.stats.records_late += 1;
            if n as u32 != r.lines {
                if is_open && (n as u32) < r.lines {
                    if let Some(o) = self.open.as_mut() {
                        o.forced = r.lines - n as u32;
                    }
                } else {
                    self.stats.records_mismatched += 1;
                }
            }
            self.apply_record(id, r);
            return;
        }
        self.pending.push_back(r);
        if self.pending.len() > PENDING_KEPT {
            self.pending.pop_front();
            self.stats.records_dropped += 1;
        }
    }

    /// The pending record whose first line is `l` (records before it were never printed:
    /// a handler level or the default handler's drop mode).
    fn match_pending(&mut self, l: &str) -> Option<Record> {
        let i = self.pending.iter().take(64).position(|r| r.first == l)?;
        for _ in 0..i {
            self.pending.pop_front();
            self.stats.records_dropped += 1;
        }
        self.pending.pop_front()
    }

    fn apply_record(&mut self, id: EntryId, r: Record) {
        self.late_from = self.late_from.max(id.0 + 1);
        let regroup = {
            let Some(e) = self.get_mut(id) else { return };
            e.source = Source::Handler;
            e.level = Some(r.level);
            let regroup = e.request_id.is_none() && r.request_id.is_some();
            if regroup {
                e.request_id = r.request_id.clone().map(Into::into);
            }
            e.handler = Some(Box::new(HandlerFacts {
                application: r.application,
                module: r.module,
                file: r.file,
                pid: r.pid,
                state: r.state,
                last_message: r.last_message,
            }));
            regroup && e.parent.is_none()
        };
        if regroup {
            self.group(id);
            self.layout_version += 1;
        }
    }
}

/// The kind and continuation mode of a Logger message's first line.
fn logger_kind(msg: &str) -> (Kind, Mode) {
    if msg.starts_with("** (") {
        return (Kind::Exception, Mode::LogReport);
    }
    if msg.ends_with(" terminating")
        && (msg.starts_with("GenServer ")
            || msg.starts_with("Task ")
            || msg.starts_with("Process ")
            || msg.starts_with(":gen_statem ")
            || msg.starts_with("gen_statem ")
            || msg.starts_with(":gen_event ")
            || msg.starts_with("Agent "))
    {
        return (Kind::Crash, Mode::LogReport);
    }
    if msg.starts_with("Child ") && msg.contains(" of Supervisor ") {
        return (Kind::Supervisor, Mode::LogReport);
    }
    if msg.starts_with("QUERY OK") || msg.starts_with("QUERY ERROR") {
        return (Kind::Query, Mode::Log);
    }
    if line::request_line(msg).is_some() {
        return (Kind::Request, Mode::Log);
    }
    if line::response_line(msg).is_some() {
        return (Kind::Response, Mode::Log);
    }
    if msg.starts_with("Processing with ") {
        return (Kind::Processing, Mode::Log);
    }
    (Kind::Log, Mode::Log)
}

/// `GenServer Shop.Cart terminating` → (`GenServer`, `Shop.Cart`).
fn crash_subject(msg: &str) -> (&str, &str) {
    let m = msg.strip_suffix(" terminating").unwrap_or(msg);
    let (b, rest) = m.split_once(' ').unwrap_or((m, ""));
    let b = b.trim_start_matches(':');
    // `Task #PID<0.1.0> started from X`, `Process Shop.Cart (#PID<0.306.0>)`.
    let p = rest.split(" started from ").next().unwrap_or(rest);
    let p = p.split(" (#PID").next().unwrap_or(p);
    (b, p)
}

/// `Child Shop.Cart of Supervisor Shop.Supervisor terminated`.
fn supervisor_subject(msg: &str) -> Option<SupervisorInfo> {
    let r = msg.strip_prefix("Child ")?;
    let (child, r) = r.split_once(" of Supervisor ")?;
    let (sup, event) = r.split_once(' ').unwrap_or((r, ""));
    Some(SupervisorInfo {
        child: child.to_owned(),
        supervisor: sup.to_owned(),
        event: event.to_owned(),
    })
}

/// `QUERY OK source="reviews" db=1.2ms decode=0.4ms queue=0.9ms idle=621.0ms`.
fn query_head(msg: &str) -> QueryInfo {
    let mut q = QueryInfo {
        ok: msg.starts_with("QUERY OK"),
        source: None,
        db_ms: 0.0,
        queue_ms: 0.0,
        sql: None,
        key: 0,
        caller: None,
    };
    for w in msg.split(' ') {
        if let Some(s) = w.strip_prefix("source=") {
            q.source = Some(s.trim_matches('"').to_owned());
        } else if let Some(v) = w.strip_prefix("db=").or_else(|| w.strip_prefix("decode=")) {
            q.db_ms += ms(v);
        } else if let Some(v) = w.strip_prefix("queue=") {
            q.queue_ms = ms(v);
        }
    }
    q
}

fn ms(v: &str) -> f32 {
    if let Some(n) = v.strip_suffix("ms") {
        n.parse().unwrap_or(0.0)
    } else if let Some(n) = v.strip_suffix("µs") {
        n.parse::<f32>().unwrap_or(0.0) / 1000.0
    } else if let Some(n) = v.strip_suffix('s') {
        n.parse::<f32>().unwrap_or(0.0) * 1000.0
    } else {
        0.0
    }
}

/// A non-frame continuation line of a Logger report or exception.
fn read_report_line(e: &mut Entry, o: &mut Open, offset: u32, l: &str) {
    // Ecto's SQL and caller lines.
    if let Some(q) = e.query.as_mut() {
        let t = l.trim_start();
        if let Some(c) = t.strip_prefix("↳ ") {
            q.caller = Some(offset);
            let _ = c;
        } else if q.sql.is_none() {
            q.sql = Some(offset);
            let sql = match t.rfind(" [") {
                Some(p) if t.ends_with(']') => &t[..p],
                _ => t,
            };
            q.key = hash_str(sql);
        }
        return;
    }
    let t = l.trim_start();
    if let Some(c) = e.crash.as_mut() {
        if let Some(r) = t.strip_prefix("Last message") {
            let at = r.find(": ").map_or(0, |p| p + 2) + (l.len() - r.len());
            c.last_message = Some((offset, at as u32));
            o.in_message = false;
            return;
        }
        if t.starts_with("State: ") {
            c.state = Some((offset, (l.len() - t.len() + 7) as u32));
            o.in_message = false;
            return;
        }
        if t.starts_with("Client ") {
            c.client = Some(offset);
            o.stack = 1;
            o.in_message = false;
            return;
        }
    }
    if let Some((module, at)) = line::exception(l) {
        let replace = match e.error.as_deref() {
            None => true,
            // `** (exit) an exception was raised:` / `** (EXIT) …`: the real one is
            // nested.
            Some(err) => {
                (err.module == "exit" || err.module == "EXIT")
                    && err.message.trim_end().ends_with("raised:")
                    || err.message.trim_end().ends_with("an exception was raised:")
            }
        };
        if replace && o.stack == 0 {
            e.error = Some(Box::new(ErrorInfo {
                module: module.to_owned(),
                message: l[at..].to_owned(),
                location: None,
                diagnostic: false,
            }));
            o.in_message = true;
        }
        return;
    }
    if o.in_message
        && !o.saw_frames
        && let Some(err) = e.error.as_mut()
    {
        if section_line(t) {
            o.in_message = false;
            return;
        }
        if err.message.len() < 4096 {
            err.message.push('\n');
            err.message.push_str(l);
        }
    }
}

/// `Pid:`, `Start Call:`, `Restart:` … (report sections, not message text).
fn section_line(t: &str) -> bool {
    [
        "Pid: ",
        "Start Call: ",
        "Restart: ",
        "Shutdown: ",
        "Type: ",
        "Initial Call: ",
        "Ancestors: ",
        "Message Queue Length: ",
        "Messages: ",
        "Links: ",
        "Dictionary: ",
        "Trapping Exits: ",
        "Status: ",
        "Heap Size: ",
        "Stack Size: ",
        "Reductions: ",
        "Neighbours:",
        "Parent: ",
        "Function: ",
        "Args: ",
    ]
    .iter()
    .any(|p| t.starts_with(p))
}

fn hash_str(s: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

fn bounded(mut s: String, max: usize) -> String {
    if s.len() > max {
        let mut end = max;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
    }
    s
}

/// For tests and the perf driver: frames of `e` on `side`.
pub fn count_side(e: &Entry, side: Side) -> usize {
    e.frames.iter().filter(|f| f.side == side).count()
}
