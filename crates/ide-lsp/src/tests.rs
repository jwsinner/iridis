//! Session tests against an in-process fake server (no Elixir needed): handshake,
//! encodings, document sync, stale and superseded requests, crash and restart, timeouts,
//! diagnostics, progress and shutdown.

use std::io::{BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::actor::Options;
use crate::launch::{Launch, Launched};
use crate::session::RestartPolicy;
use crate::transport;
use crate::types::Failure;
use crate::*;

const T: Duration = Duration::from_secs(5);

/// The server side of one fake connection.
struct Conn {
    rx: BufReader<std::io::PipeReader>,
    tx: std::io::PipeWriter,
    /// Every message received, for assertions.
    log: Arc<Mutex<Vec<Value>>>,
}

impl Conn {
    fn recv(&mut self) -> Option<Value> {
        let mut buf = Vec::new();
        match transport::read_message(&mut self.rx, &mut buf) {
            Ok(true) => {
                let v: Value = serde_json::from_slice(&buf).unwrap();
                self.log.lock().unwrap().push(v.clone());
                Some(v)
            }
            _ => None,
        }
    }

    /// Next message with `method`, answering nothing else.
    fn until(&mut self, method: &str) -> Option<Value> {
        loop {
            let m = self.recv()?;
            if m["method"] == method {
                return Some(m);
            }
        }
    }

    fn send(&mut self, v: Value) {
        let body = serde_json::to_vec(&v).unwrap();
        let _ = transport::write_message(&mut self.tx, &body);
    }

    fn reply(&mut self, req: &Value, result: Value) {
        self.send(json!({"jsonrpc": "2.0", "id": req["id"], "result": result}));
    }

    /// Answers `initialize` with `caps` and waits for `initialized`.
    fn handshake(&mut self, caps: Value) {
        let init = self.until("initialize").unwrap();
        assert_eq!(
            init["params"]["capabilities"]["general"]["positionEncodings"],
            json!(["utf-8", "utf-16"])
        );
        self.reply(
            &init,
            json!({"capabilities": caps, "serverInfo": {"name": "Fake", "version": "1"}}),
        );
        self.until("initialized").unwrap();
    }
}

type Body = Arc<dyn Fn(Conn, u32) + Send + Sync>;

struct FakeLauncher {
    body: Body,
    launches: Arc<AtomicU32>,
    log: Arc<Mutex<Vec<Value>>>,
    /// The fake server's CPU time, for the watchdog.
    cpu: Option<Arc<dyn Fn() -> Option<Duration> + Send + Sync>>,
    /// A real process tree the session owns beside the fake connection (stop tests).
    process: Option<Arc<dyn Fn() -> ide_proc::OwnedProcess + Send + Sync>>,
    /// The engine lock's folder (ADR 1232); `None`: no lock.
    lock_dir: Option<PathBuf>,
}

impl Launch for FakeLauncher {
    fn prepare(&mut self, _: &mut dyn FnMut(Event) -> bool) -> Result<(), Failure> {
        Ok(())
    }

    fn launch(&mut self) -> std::io::Result<Launched> {
        let (srv_rx, cli_tx) = std::io::pipe()?;
        let (cli_rx, srv_tx) = std::io::pipe()?;
        let n = self.launches.fetch_add(1, Ordering::SeqCst) + 1;
        let body = self.body.clone();
        let conn = Conn {
            rx: BufReader::new(srv_rx),
            tx: srv_tx,
            log: self.log.clone(),
        };
        std::thread::spawn(move || body(conn, n));
        Ok(Launched {
            stdin: Box::new(cli_tx),
            stdout: Box::new(cli_rx),
            stderr: None,
            process: self.process.as_ref().map(|f| f()),
            cpu: self.cpu.as_ref().map(|f| {
                let f = f.clone();
                Box::new(move || f()) as crate::launch::CpuProbe
            }),
        })
    }

    fn engine_lock_dir(&self) -> Option<PathBuf> {
        self.lock_dir.clone()
    }
}

struct Harness {
    session: Session,
    events: Receiver<Event>,
    log: Arc<Mutex<Vec<Value>>>,
    launches: Arc<AtomicU32>,
    root: PathBuf,
}

fn harness(opts: Options, body: impl Fn(Conn, u32) + Send + Sync + 'static) -> Harness {
    harness_cpu(opts, None, body)
}

fn harness_cpu(
    opts: Options,
    cpu: Option<Arc<dyn Fn() -> Option<Duration> + Send + Sync>>,
    body: impl Fn(Conn, u32) + Send + Sync + 'static,
) -> Harness {
    harness_with(opts, cpu, None, body)
}

fn harness_with(
    opts: Options,
    cpu: Option<Arc<dyn Fn() -> Option<Duration> + Send + Sync>>,
    lock_dir: Option<PathBuf>,
    body: impl Fn(Conn, u32) + Send + Sync + 'static,
) -> Harness {
    let log = Arc::new(Mutex::new(Vec::new()));
    let launches = Arc::new(AtomicU32::new(0));
    let root = std::env::temp_dir().join("ide-lsp-fake");
    let (session, events) = Session::start_with(
        Box::new(FakeLauncher {
            body: Arc::new(body),
            launches: launches.clone(),
            log: log.clone(),
            cpu,
            process: None,
            lock_dir,
        }),
        root.clone(),
        opts,
    )
    .unwrap();
    Harness {
        session,
        events,
        log,
        launches,
        root,
    }
}

fn opts() -> Options {
    Options {
        settings: Some(json!({"compileOnType": false})),
        restart: RestartPolicy {
            max_restarts: 2,
            initial_backoff: Duration::from_millis(20),
            max_backoff: Duration::from_millis(50),
            healthy_after: Duration::from_secs(60),
        },
        request_timeout: Duration::from_secs(5),
        initialize_timeout: Duration::from_secs(5),
        waker: None,
        watchdog: crate::WatchdogPolicy::default(),
        engine_lock: true,
        engine: crate::engine::EngineTimes::default(),
    }
}

impl Harness {
    fn path(&self, name: &str) -> PathBuf {
        uri::normalize(&self.root.join(name))
    }

    /// Waits for an event matching `f`, returning it.
    fn wait_for(&self, what: &str, mut f: impl FnMut(&Event) -> bool) -> Event {
        let deadline = std::time::Instant::now() + T;
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            match self.events.recv_timeout(left) {
                Ok(e) if f(&e) => return e,
                Ok(_) => {}
                Err(_) => panic!("timed out waiting for {what}"),
            }
        }
    }

    fn wait_ready(&self) -> Arc<Capabilities> {
        match self.wait_for("ready", |e| matches!(e, Event::Status(Status::Ready(_)))) {
            Event::Status(Status::Ready(c)) => c,
            _ => unreachable!(),
        }
    }

    fn sent(&self, method: &str) -> Vec<Value> {
        self.log
            .lock()
            .unwrap()
            .iter()
            .filter(|m| m["method"] == method)
            .cloned()
            .collect()
    }
}

fn loc(uri: &str, l: u32, c0: u32, c1: u32) -> Value {
    json!({"uri": uri, "range": {"start": {"line": l, "character": c0}, "end": {"line": l, "character": c1}}})
}

const TEXT: &str = "x = \"😀\" <> foo()\ny = 1\n";

#[test]
fn handshake_utf16_definition_and_sync() {
    let mut h = harness(opts(), |mut c, _| {
        c.handshake(json!({"textDocumentSync": {"openClose": true, "change": 2}, "definitionProvider": true}));
        loop {
            let Some(m) = c.recv() else { return };
            if m["method"] == "textDocument/definition" {
                // "foo" is at byte column 14, UTF-16 column 12.
                assert_eq!(m["params"]["position"], json!({"line": 0, "character": 12}));
                let u = m["params"]["textDocument"]["uri"]
                    .as_str()
                    .unwrap()
                    .to_owned();
                c.reply(&m, json!([loc(&u, 0, 12, 15)]));
            } else if m["method"] == "shutdown" {
                c.reply(&m, Value::Null);
            } else if m["method"] == "exit" {
                return;
            }
        }
    });
    let p = h.path("a.ex");
    // Opened before the server is ready: sent with didOpen once it is.
    h.session.open(&p, 1, TEXT);
    let caps = h.wait_ready();
    assert_eq!(caps.position_encoding, PositionEncoding::Utf16);
    let r = h
        .session
        .definition(&p, 1, TextPos::new(0, 14))
        .wait(T)
        .unwrap();
    assert_eq!(
        r,
        vec![Location {
            path: p.clone(),
            range: TextRange {
                start: TextPos::new(0, 14),
                end: TextPos::new(0, 17)
            }
        }]
    );
    match h.wait_for("semantic ready", |e| {
        matches!(e, Event::SemanticReady { .. })
    }) {
        Event::SemanticReady { since_spawn } => assert!(since_spawn < T),
        _ => unreachable!(),
    }
    // Incremental change: replace "foo" (bytes 14..17) with "bär"; range sent in UTF-16.
    h.session
        .change(&p, 2, vec![TextChange::replace(14..17, "bär")]);
    // Version not newer: ignored with a warning.
    h.session.change(&p, 2, vec![TextChange::insert(0, "zzz")]);
    h.wait_for(
        "ignored change",
        |e| matches!(e, Event::Log { text, .. } if text.contains("not newer")),
    );
    assert!(h.session.stop_and_wait(T));

    let opens = h.sent("textDocument/didOpen");
    assert_eq!(opens.len(), 1);
    assert_eq!(opens[0]["params"]["textDocument"]["version"], 1);
    assert_eq!(opens[0]["params"]["textDocument"]["languageId"], "elixir");
    assert_eq!(opens[0]["params"]["textDocument"]["text"], TEXT);
    let changes = h.sent("textDocument/didChange");
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0]["params"]["textDocument"]["version"], 2);
    assert_eq!(
        changes[0]["params"]["contentChanges"][0]["range"],
        json!({"start": {"line": 0, "character": 12}, "end": {"line": 0, "character": 15}})
    );
    assert_eq!(changes[0]["params"]["contentChanges"][0]["text"], "bär");
    // Settings went out right after initialized; shutdown then exit at stop.
    assert_eq!(
        h.sent("workspace/didChangeConfiguration")[0]["params"]["settings"],
        json!({"compileOnType": false})
    );
    assert_eq!(h.sent("shutdown").len(), 1);
    assert_eq!(h.sent("exit").len(), 1);
}

#[test]
fn utf8_negotiated_and_full_sync() {
    let mut h = harness(opts(), |mut c, _| {
        c.handshake(json!({"positionEncoding": "utf-8", "textDocumentSync": 1}));
        while let Some(m) = c.recv() {
            if m["method"] == "textDocument/hover" {
                assert_eq!(m["params"]["position"], json!({"line": 0, "character": 14}));
                c.reply(&m, json!({"contents": {"kind": "markdown", "value": "docs"},
                    "range": {"start": {"line": 0, "character": 14}, "end": {"line": 0, "character": 17}}}));
            }
        }
    });
    let p = h.path("b.ex");
    h.session.open(&p, 1, TEXT);
    assert_eq!(h.wait_ready().position_encoding, PositionEncoding::Utf8);
    let hov = h
        .session
        .hover(&p, 1, TextPos::new(0, 14))
        .wait(T)
        .unwrap()
        .unwrap();
    assert_eq!(hov.markdown, "docs");
    assert_eq!(hov.range.unwrap().start, TextPos::new(0, 14));
    h.session.change(&p, 2, vec![TextChange::insert(0, "# ")]);
    h.session.save(&p);
    assert!(h.session.stop_and_wait(T));
    let ch = h.sent("textDocument/didChange");
    assert_eq!(
        ch[0]["params"]["contentChanges"],
        json!([{"text": format!("# {TEXT}")}])
    );
    assert_eq!(h.sent("textDocument/didSave").len(), 1);
}

#[test]
fn stale_and_superseded_requests() {
    let (go_tx, go_rx) = mpsc::channel::<()>();
    let go_rx = Mutex::new(go_rx);
    let mut h = harness(opts(), move |mut c, _| {
        c.handshake(json!({"textDocumentSync": {"openClose": true, "change": 2}}));
        let mut held = Vec::new();
        while let Some(m) = c.recv() {
            match m["method"].as_str() {
                Some("textDocument/definition") | Some("textDocument/hover") => held.push(m),
                Some("textDocument/didChange") => {
                    // Answer everything held, after the change: those answers are stale.
                    go_rx.lock().unwrap().recv().unwrap();
                    for r in held.drain(..) {
                        let u = r["params"]["textDocument"]["uri"]
                            .as_str()
                            .unwrap()
                            .to_owned();
                        c.reply(&r, json!([loc(&u, 1, 0, 1)]));
                    }
                }
                _ => {}
            }
        }
    });
    let p = h.path("c.ex");
    h.session.open(&p, 1, TEXT);
    h.wait_ready();
    let first_hover = h.session.hover(&p, 1, TextPos::new(0, 0));
    let second_hover = h.session.hover(&p, 1, TextPos::new(0, 1));
    let def = h.session.definition(&p, 1, TextPos::new(0, 0));
    // The first hover is superseded by the second.
    assert_eq!(first_hover.wait(T), Err(LspError::Cancelled));
    // The change makes both pending requests stale at once (no waiting for answers).
    h.session.change(&p, 2, vec![TextChange::insert(0, " ")]);
    assert_eq!(def.wait(T), Err(LspError::Stale));
    assert_eq!(second_hover.wait(T), Err(LspError::Stale));
    // A request at an old version is stale before it is sent.
    assert_eq!(
        h.session.definition(&p, 1, TextPos::new(0, 0)).wait(T),
        Err(LspError::Stale)
    );
    // Not open.
    assert!(matches!(
        h.session
            .definition(h.path("nope.ex"), 1, TextPos::new(0, 0))
            .wait(T),
        Err(LspError::NotOpen(_))
    ));
    go_tx.send(()).unwrap();
    // Dropping a pending ticket cancels it at the server.
    drop(h.session.definition(&p, 2, TextPos::new(0, 0)));
    std::thread::sleep(Duration::from_millis(100));
    assert!(h.session.stop_and_wait(T));
    let cancels = h.sent("$/cancelRequest");
    assert!(cancels.len() >= 4, "{cancels:?}");
}

#[test]
fn crash_mid_request_restarts_and_reopens() {
    let mut h = harness(opts(), |mut c, n| {
        c.handshake(json!({"textDocumentSync": {"openClose": true, "change": 2}}));
        while let Some(m) = c.recv() {
            if m["method"] == "textDocument/definition" {
                if n == 1 {
                    return; // crash: drop both pipes with the request in flight
                }
                let u = m["params"]["textDocument"]["uri"]
                    .as_str()
                    .unwrap()
                    .to_owned();
                c.reply(&m, json!(loc(&u, 1, 0, 1)));
            }
        }
    });
    let p = h.path("d.ex");
    h.session.open(&p, 1, TEXT);
    h.wait_ready();
    let r = h.session.definition(&p, 1, TextPos::new(0, 0)).wait(T);
    assert_eq!(r, Err(LspError::ServerCrashed));
    match h.wait_for("crash", |e| {
        matches!(e, Event::Status(Status::Crashed { .. }))
    }) {
        Event::Status(Status::Crashed { restart_in, .. }) => assert!(restart_in.is_some()),
        _ => unreachable!(),
    }
    h.wait_for("restart", |e| {
        matches!(e, Event::Status(Status::Starting { attempt: 2 }))
    });
    h.wait_ready();
    // Edits made while down are in the reopened text.
    let r = h
        .session
        .definition(&p, 1, TextPos::new(0, 0))
        .wait(T)
        .unwrap();
    assert_eq!(r[0].range.start, TextPos::new(1, 0));
    assert!(h.session.stop_and_wait(T));
    assert_eq!(h.launches.load(Ordering::SeqCst), 2);
    assert_eq!(h.sent("textDocument/didOpen").len(), 2);
}

#[test]
fn gives_up_after_repeated_crashes_and_restarts_on_request() {
    let mut h = harness(opts(), |mut c, n| {
        if n <= 3 {
            let init = c.until("initialize").unwrap();
            c.reply(&init, json!({"capabilities": {}}));
            return; // crash right after initialize
        }
        c.handshake(json!({}));
        while c.recv().is_some() {}
    });
    h.wait_for("gave up", |e| {
        matches!(e, Event::Status(Status::Failed(f)) if matches!(**f, Failure::GaveUp { restarts: 2 }))
    });
    assert_eq!(h.launches.load(Ordering::SeqCst), 3);
    assert_eq!(
        h.session
            .definition(h.path("x.ex"), 1, TextPos::new(0, 0))
            .wait(T),
        Err(LspError::NotReady)
    );
    h.session.restart();
    h.wait_ready();
    assert!(h.session.stop_and_wait(T));
}

#[test]
fn references_and_watched_files() {
    let h = harness(opts(), |mut c, _| {
        c.handshake(json!({"textDocumentSync": {"openClose": true, "change": 2}, "referencesProvider": true}));
        while let Some(m) = c.recv() {
            if m["method"] == "textDocument/references" {
                assert_eq!(m["params"]["position"], json!({"line": 0, "character": 12}));
                assert_eq!(m["params"]["context"]["includeDeclaration"], true);
                let u = m["params"]["textDocument"]["uri"]
                    .as_str()
                    .unwrap()
                    .to_owned();
                c.reply(&m, json!([loc(&u, 0, 12, 15), loc(&u, 1, 0, 1)]));
            }
        }
    });
    let p = h.path("r.ex");
    h.session.open(&p, 1, TEXT);
    h.wait_ready();
    let r = h
        .session
        .references(&p, 1, TextPos::new(0, 14), true)
        .wait(T)
        .unwrap();
    assert_eq!(r.len(), 2);
    assert_eq!(r[0].range.start, TextPos::new(0, 14));
    assert_eq!(r[1].range.start, TextPos::new(1, 0));
    h.session
        .files_changed(&[(h.path("other.ex"), crate::types::FileChange::Deleted)]);
    let deadline = std::time::Instant::now() + T;
    while h.sent("workspace/didChangeWatchedFiles").is_empty() {
        assert!(
            std::time::Instant::now() < deadline,
            "no didChangeWatchedFiles"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    let n = &h.sent("workspace/didChangeWatchedFiles")[0]["params"]["changes"][0];
    assert_eq!(n["type"], 3);
    assert!(n["uri"].as_str().unwrap().ends_with("/other.ex"));
}

#[test]
fn formatting_applies_edits_in_utf16_and_handles_null_and_stale() {
    // Expert's shape: whole-line edits, last edit first, UTF-16 columns.
    let h = harness(opts(), |mut c, _| {
        c.handshake(json!({"textDocumentSync": {"openClose": true, "change": 2}, "documentFormattingProvider": true}));
        let mut n = 0;
        while let Some(m) = c.recv() {
            if m["method"] != "textDocument/formatting" {
                continue;
            }
            n += 1;
            assert_eq!(m["params"]["options"]["tabSize"], 2);
            match n {
                1 => c.reply(
                    &m,
                    json!([
                        {"range": {"start": {"line": 1, "character": 0}, "end": {"line": 2, "character": 0}},
                         "newText": "y = 1\n"},
                        // After the emoji (two UTF-16 units, four bytes): column 10 is
                        // after `<>`; inserts at one position keep their order.
                        {"range": {"start": {"line": 0, "character": 10}, "end": {"line": 0, "character": 10}},
                         "newText": " "},
                        {"range": {"start": {"line": 0, "character": 8}, "end": {"line": 0, "character": 8}},
                         "newText": " "},
                        {"range": {"start": {"line": 0, "character": 8}, "end": {"line": 0, "character": 8}},
                         "newText": "<"},
                        {"range": {"start": {"line": 0, "character": 8}, "end": {"line": 0, "character": 9}},
                         "newText": ""},
                    ]),
                ),
                2 => c.reply(&m, Value::Null),
                3 => c.reply(&m, json!([])),
                // 4: answered after the document changed.
                _ => {
                    thread::sleep(Duration::from_millis(100));
                    c.reply(&m, json!([]));
                }
            }
        }
    });
    let p = h.path("f.ex");
    let text = "x = \"😀\"<>foo()\ny  =  1\n";
    h.session.open(&p, 1, text);
    h.wait_ready();
    let opts = FormatOptions::default();
    let out = h.session.format(&p, 1, opts).wait(T).unwrap().unwrap();
    assert_eq!(out, "x = \"😀\" <> foo()\ny = 1\n");
    assert_eq!(h.session.format(&p, 1, opts).wait(T).unwrap(), None);
    assert_eq!(
        h.session.format(&p, 1, opts).wait(T).unwrap().as_deref(),
        Some(text)
    );
    // A request at an old version fails before it is sent; an edit while in flight too.
    assert!(matches!(
        h.session.format(&p, 0, opts).wait(T),
        Err(LspError::Stale)
    ));
    let pending = h.session.format(&p, 1, opts);
    h.session.change(&p, 2, vec![TextChange::insert(0, "#\n")]);
    assert!(matches!(pending.wait(T), Err(LspError::Stale)));
}

/// O-02 (ADR 0860): code actions carry the server's overlapping diagnostics as context;
/// answers come back as byte columns, from `documentChanges` and `changes`; bare commands
/// are dropped; an edit in flight makes the answer stale.
#[test]
fn code_actions_with_context_edits_and_staleness() {
    let h = harness(opts(), |mut c, _| {
        c.handshake(json!({"textDocumentSync": {"openClose": true, "change": 2}, "codeActionProvider": true}));
        let mut uri = String::new();
        let mut n = 0;
        while let Some(m) = c.recv() {
            match m["method"].as_str() {
                Some("textDocument/didOpen") => {
                    uri = m["params"]["textDocument"]["uri"]
                        .as_str()
                        .unwrap()
                        .to_owned();
                    let d = json!([
                        {"range": {"start": {"line": 1, "character": 0}, "end": {"line": 1, "character": 1}}, "message": "variable \"y\" is unused", "severity": 2, "source": "Elixir"},
                        {"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}}, "message": "elsewhere", "severity": 2}
                    ]);
                    c.send(json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {"uri": uri, "version": 1, "diagnostics": d}}));
                }
                Some("textDocument/codeAction") => {
                    n += 1;
                    let ctx = &m["params"]["context"]["diagnostics"];
                    assert_eq!(ctx.as_array().unwrap().len(), 1, "{ctx}");
                    assert_eq!(ctx[0]["message"], "variable \"y\" is unused");
                    if n == 2 {
                        thread::sleep(Duration::from_millis(100));
                    }
                    c.reply(&m, json!([
                        {"title": "Rename to _y", "kind": "quickfix", "isPreferred": true,
                         "diagnostics": [ctx[0]],
                         "edit": {"documentChanges": [{"textDocument": {"uri": uri, "version": 1},
                            "edits": [{"range": {"start": {"line": 1, "character": 0}, "end": {"line": 1, "character": 1}}, "newText": "_y"}]}]}},
                        {"title": "Organize aliases", "kind": "source.organizeImports",
                         "edit": {"changes": {uri.clone(): [{"range": {"start": {"line": 0, "character": 10}, "end": {"line": 0, "character": 10}}, "newText": " "}]}}},
                        {"title": "Run a server command", "command": "x.y", "arguments": []}
                    ]));
                }
                _ => {}
            }
        }
    });
    let p = h.path("a.ex");
    h.session.open(&p, 1, TEXT);
    h.wait_ready();
    h.wait_for("diagnostics", |e| matches!(e, Event::Diagnostics(_)));
    let range = TextRange {
        start: TextPos::new(1, 0),
        end: TextPos::new(1, 1),
    };
    let acts = h.session.code_actions(&p, 1, range).wait(T).unwrap();
    assert_eq!(acts.len(), 2, "{acts:?}");
    assert!(acts[0].is_quickfix() && acts[0].preferred);
    assert_eq!(acts[0].fixes, vec!["variable \"y\" is unused".to_owned()]);
    assert_eq!(acts[0].edits[0].path, p);
    assert_eq!(acts[0].edits[0].version, Some(1));
    assert_eq!(acts[0].edits[0].edits[0].new_text, "_y");
    assert!(!acts[1].is_quickfix());
    // UTF-16 column 10 (after the emoji) is byte column 12.
    assert_eq!(acts[1].edits[0].edits[0].range.start, TextPos::new(0, 12));
    // An edit while the request is in flight: stale.
    let pending = h.session.code_actions(&p, 1, range);
    h.session.change(&p, 2, vec![TextChange::insert(0, "#\n")]);
    assert!(matches!(pending.wait(T), Err(LspError::Stale)));
    assert!(matches!(
        h.session.code_actions(&p, 1, range).wait(T),
        Err(LspError::Stale)
    ));
}

#[test]
fn timeout_diagnostics_progress_and_server_requests() {
    let mut o = opts();
    o.request_timeout = Duration::from_millis(100);
    let mut h = harness(o, |mut c, _| {
        c.handshake(json!({"textDocumentSync": {"openClose": true, "change": 2}}));
        let mut uri = String::new();
        while let Some(m) = c.recv() {
            match m["method"].as_str() {
                Some("textDocument/didOpen") => {
                    uri = m["params"]["textDocument"]["uri"]
                        .as_str()
                        .unwrap()
                        .to_owned();
                    c.send(json!({"jsonrpc": "2.0", "id": 7, "method": "window/workDoneProgress/create", "params": {"token": 5}}));
                    c.send(json!({"jsonrpc": "2.0", "method": "$/progress", "params": {"token": 5, "value": {"kind": "begin", "title": "Building lib"}}}));
                    c.send(json!({"jsonrpc": "2.0", "method": "$/progress", "params": {"token": 5, "value": {"kind": "report", "message": "compiling", "percentage": 40}}}));
                    c.send(json!({"jsonrpc": "2.0", "method": "$/progress", "params": {"token": 5, "value": {"kind": "end"}}}));
                    c.send(json!({"jsonrpc": "2.0", "id": 8, "method": "workspace/configuration", "params": {"items": [{}, {}]}}));
                    c.send(json!({"jsonrpc": "2.0", "id": 9, "method": "made/up", "params": {}}));
                }
                Some("textDocument/didChange") => {
                    // Versioned diagnostics for v1 (stale: the document is at v2) are
                    // dropped; unversioned ones are delivered with the document's version.
                    let d = json!([{"range": {"start": {"line": 0, "character": 12}, "end": {"line": 0, "character": 15}}, "message": "undefined function foo/0", "severity": 1, "source": "Elixir"}]);
                    c.send(json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {"uri": uri, "version": 1, "diagnostics": d}}));
                    c.send(json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {"uri": uri, "diagnostics": d}}));
                }
                _ => {} // never answers requests: they time out
            }
        }
    });
    let p = h.path("e.ex");
    h.session.open(&p, 1, TEXT);
    h.wait_ready();
    let mut seen = Vec::new();
    h.wait_for("progress end", |e| {
        if let Event::Progress(p) = e {
            seen.push(p.clone());
        }
        matches!(e, Event::Progress(p) if p.done)
    });
    assert_eq!(seen.len(), 3);
    assert!(
        seen.iter()
            .all(|p| p.title == "Building lib" && p.token == "5")
    );
    assert_eq!(seen[1].percentage, Some(40));
    let t = h.session.hover(&p, 1, TextPos::new(0, 0));
    assert_eq!(t.wait(T), Err(LspError::Timeout));
    h.session
        .change(&p, 2, vec![TextChange::insert(TEXT.len(), "\n")]);
    match h.wait_for("diagnostics", |e| matches!(e, Event::Diagnostics(_))) {
        Event::Diagnostics(d) => {
            assert_eq!(d.server_version, None);
            assert_eq!(d.doc_version, Some(2));
            assert_eq!(d.path, p);
            assert_eq!(d.diagnostics[0].severity, Severity::Error);
            // UTF-16 column 12 → byte column 14.
            assert_eq!(d.diagnostics[0].range.start, TextPos::new(0, 14));
            // Byte offsets into the document text at doc_version ("foo" = 14..17).
            assert_eq!(d.diagnostics[0].offsets, Some(14..17));
        }
        _ => unreachable!(),
    }
    assert!(h.session.stop_and_wait(T));
    let log = h.log.lock().unwrap();
    let answer = |id: i64| {
        log.iter()
            .find(|m| m["id"] == id && m.get("method").is_none())
            .cloned()
    };
    assert_eq!(answer(7).unwrap()["result"], Value::Null);
    assert_eq!(
        answer(8).unwrap()["result"],
        json!([{"compileOnType": false}, {"compileOnType": false}])
    );
    assert_eq!(answer(9).unwrap()["error"]["code"], -32601);
}

#[test]
fn waker_fires() {
    let n = Arc::new(AtomicU32::new(0));
    let mut o = opts();
    let n2 = n.clone();
    o.waker = Some(Arc::new(move || {
        n2.fetch_add(1, Ordering::Relaxed);
    }));
    let mut h = harness(o, |mut c, _| {
        c.handshake(json!({}));
        while c.recv().is_some() {}
    });
    h.wait_ready();
    // The waker runs just after each event is queued, so the Ready event can be seen
    // before its wake-up lands: poll briefly.
    let deadline = Instant::now() + T;
    while n.load(Ordering::Relaxed) < 2 && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
    assert!(n.load(Ordering::Relaxed) >= 2); // Starting, Ready
    assert!(h.session.stop_and_wait(T));
}

#[test]
fn restart_policy_delays() {
    let p = RestartPolicy::default();
    assert_eq!(p.delay(0), Duration::from_millis(500));
    assert_eq!(p.delay(1), Duration::from_secs(1));
    assert_eq!(p.delay(4), Duration::from_secs(8));
    assert_eq!(p.delay(5), Duration::from_secs(15));
    assert_eq!(p.delay(99), Duration::from_secs(15));
}

#[allow(dead_code)]
fn _assert_send(s: Session, p: Pending<Vec<Location>>) {
    fn send<T: Send>(_: T) {}
    send(s);
    send(p);
    let _ = Path::new("");
    let _ = std::io::sink().flush();
}

/// EXP-05: one malformed item (a negative column, a `null` range, an unknown field type)
/// drops that item only, with a log line; the rest of the message is delivered. On main a
/// bad diagnostic dropped the whole publish (the file kept its previous, fixed
/// diagnostics) and a bad completion item failed the whole list.
#[test]
fn one_malformed_item_drops_only_itself() {
    let h = harness(opts(), |mut c, _| {
        c.handshake(json!({"textDocumentSync": {"openClose": true, "change": 2}, "completionProvider": {}, "definitionProvider": true, "codeActionProvider": true}));
        let r = |l: i64, c0: i64, c1: i64| json!({"start": {"line": l, "character": c0}, "end": {"line": l, "character": c1}});
        while let Some(m) = c.recv() {
            let uri = m["params"]["textDocument"]["uri"].clone();
            match m["method"].as_str() {
                Some("textDocument/didOpen") => {
                    // The old set, then a new one with one bad item.
                    c.send(json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {"uri": uri, "version": 1, "diagnostics": [
                        {"range": r(1, 0, 1), "message": "old, fixed since", "severity": 1}]}}));
                    c.send(json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {"uri": uri, "version": 1, "diagnostics": [
                        {"range": r(0, 0, 1), "message": "first", "severity": 2},
                        {"range": r(0, -1, 1), "message": "bad column", "severity": 2},
                        {"range": r(1, 0, 1), "message": "third", "severity": 1}]}}));
                }
                Some("textDocument/completion") => c.reply(&m, json!({"isIncomplete": false, "items": [
                    {"label": "random/0", "kind": 3},
                    {"label": "bad", "textEdit": {"range": r(0, -1, 0), "newText": "bad"}},
                    {"label": "reduce/3", "kind": 3}]})),
                Some("textDocument/definition") => c.reply(&m, json!([
                    {"uri": uri, "range": r(1, 0, 1)},
                    {"uri": uri, "range": null},
                ])),
                Some("textDocument/codeAction") => c.reply(&m, json!([
                    {"title": "Good", "kind": "quickfix", "edit": {"changes": {uri.as_str().unwrap(): [{"range": r(0, 0, 0), "newText": "#"}]}}},
                    {"title": 7},
                ])),
                _ => {}
            }
        }
    });
    let p = h.path("m.ex");
    h.session.open(&p, 1, TEXT);
    h.wait_ready();
    h.wait_for(
        "the old set",
        |e| matches!(e, Event::Diagnostics(d) if d.diagnostics.len() == 1),
    );
    match h.wait_for("the new set", |e| {
        matches!(e, Event::Diagnostics(_) | Event::Log { .. })
            && !matches!(e, Event::Log { text, .. } if !text.contains("publishDiagnostics"))
    }) {
        Event::Log { text, .. } => {
            assert!(text.contains("1 malformed item"), "{text}");
            match h.wait_for("diagnostics", |e| matches!(e, Event::Diagnostics(_))) {
                Event::Diagnostics(d) => {
                    let msgs: Vec<_> = d.diagnostics.iter().map(|x| x.message.as_str()).collect();
                    assert_eq!(msgs, ["first", "third"]);
                }
                _ => unreachable!(),
            }
        }
        other => panic!("expected the dropped item's log line first, got {other:?}"),
    }
    let c = h
        .session
        .completion(&p, 1, TextPos::new(0, 0), CompletionTrigger::Invoked)
        .wait(T)
        .unwrap();
    let labels: Vec<_> = c.items.iter().map(|i| i.label.as_str()).collect();
    assert_eq!(labels, ["random/0", "reduce/3"]);
    let d = h
        .session
        .definition(&p, 1, TextPos::new(0, 0))
        .wait(T)
        .unwrap();
    assert_eq!(d.len(), 1);
    assert_eq!(d[0].range.start, TextPos::new(1, 0));
    let range = TextRange {
        start: TextPos::new(0, 0),
        end: TextPos::new(0, 0),
    };
    let a = h.session.code_actions(&p, 1, range).wait(T).unwrap();
    assert_eq!(a.len(), 1);
    assert_eq!(a[0].title, "Good");
}

/// EXP-09: after a crash, every open document is replayed with its current version and
/// text, including changes made while the server was down.
#[test]
fn restart_replays_documents_at_their_current_version() {
    let (tx, rx) = mpsc::channel::<()>();
    let tx = Mutex::new(Some(tx));
    let mut h = harness(opts(), move |mut c, n| {
        c.handshake(json!({"textDocumentSync": {"openClose": true, "change": 2}}));
        if n == 1 {
            // Crash once both documents are open, and hold the restart until the test has
            // edited one of them while no server runs.
            let mut opened = 0;
            while let Some(m) = c.recv() {
                if m["method"] == "textDocument/didOpen" {
                    opened += 1;
                    if opened == 2 {
                        break;
                    }
                }
            }
            drop(c);
            if let Some(t) = tx.lock().unwrap().take() {
                let _ = t.send(());
            }
            return;
        }
        while c.recv().is_some() {}
    });
    let a = h.path("a.ex");
    let b = h.path("b.ex");
    h.session.open(&a, 1, "a = 1\n");
    h.session.open(&b, 4, "b = 1\n");
    h.wait_ready();
    rx.recv_timeout(T).unwrap();
    h.wait_for("crash", |e| {
        matches!(e, Event::Status(Status::Crashed { .. }))
    });
    h.session
        .change(&b, 5, vec![TextChange::insert(0, "# edited while down\n")]);
    h.wait_for("restart", |e| {
        matches!(e, Event::Status(Status::Starting { attempt: 2 }))
    });
    h.wait_ready();
    assert!(h.session.stop_and_wait(T));
    let opens = h.sent("textDocument/didOpen");
    assert_eq!(opens.len(), 4, "{opens:?}");
    let replay: Vec<(String, i64, String)> = opens[2..]
        .iter()
        .map(|o| {
            let d = &o["params"]["textDocument"];
            (
                d["uri"]
                    .as_str()
                    .unwrap()
                    .rsplit('/')
                    .next()
                    .unwrap()
                    .to_owned(),
                d["version"].as_i64().unwrap(),
                d["text"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        replay,
        [
            ("a.ex".to_owned(), 1, "a = 1\n".to_owned()),
            (
                "b.ex".to_owned(),
                5,
                "# edited while down\nb = 1\n".to_owned()
            )
        ]
    );
}

/// EXP-10: a publish for an older version than the document's is dropped; the next one at
/// the current version replaces the set, an empty one clears it.
#[test]
fn diagnostics_for_an_older_version_are_dropped() {
    let h = harness(opts(), |mut c, _| {
        c.handshake(json!({"textDocumentSync": {"openClose": true, "change": 2}}));
        let mut uri = Value::Null;
        while let Some(m) = c.recv() {
            match m["method"].as_str() {
                Some("textDocument/didOpen") => uri = m["params"]["textDocument"]["uri"].clone(),
                Some("textDocument/didChange") => {
                    let v = m["params"]["textDocument"]["version"].as_i64().unwrap();
                    if v == 3 {
                        let d = json!([{"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}}, "message": "computed at v2", "severity": 1}]);
                        c.send(json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {"uri": uri, "version": 2, "diagnostics": d}}));
                        c.send(json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {"uri": uri, "version": 3, "diagnostics": []}}));
                    }
                }
                _ => {}
            }
        }
    });
    let p = h.path("v.ex");
    h.session.open(&p, 1, TEXT);
    h.wait_ready();
    h.session.change(&p, 2, vec![TextChange::insert(0, "#\n")]);
    h.session.change(&p, 3, vec![TextChange::insert(0, "#\n")]);
    match h.wait_for("diagnostics", |e| matches!(e, Event::Diagnostics(_))) {
        Event::Diagnostics(d) => {
            assert_eq!(d.server_version, Some(3), "the v2 publish was delivered");
            assert!(d.diagnostics.is_empty());
        }
        _ => unreachable!(),
    }
}

/// EXP-11: requests from the server are answered from the session thread, before and after
/// `initialize` is answered, with numeric and string ids, and never block what follows:
/// a server that waits for its `workspace/configuration` answer before it answers
/// `initialize` still starts.
#[test]
fn server_requests_are_answered_and_never_block() {
    let h = harness(opts(), |mut c, _| {
        let init = c.until("initialize").unwrap();
        c.send(json!({"jsonrpc": "2.0", "id": "cfg", "method": "workspace/configuration", "params": {"items": [{"section": "expert"}]}}));
        c.send(json!({"jsonrpc": "2.0", "id": 41, "method": "window/workDoneProgress/create", "params": {"token": "t"}}));
        // Blocks until both are answered (a server that waits for them).
        let mut answered = 0;
        while answered < 2 {
            let m = c.recv().unwrap();
            if m.get("method").is_none() && (m["id"] == "cfg" || m["id"] == 41) {
                answered += 1;
            }
        }
        c.reply(&init, json!({"capabilities": {"textDocumentSync": 1}}));
        c.until("initialized").unwrap();
        c.send(json!({"jsonrpc": "2.0", "id": 42, "method": "client/registerCapability", "params": {"registrations": [{"id": "w", "method": "workspace/didChangeWatchedFiles"}]}}));
        c.send(json!({"jsonrpc": "2.0", "id": 43, "method": "client/unregisterCapability", "params": {"unregisterations": []}}));
        c.send(json!({"jsonrpc": "2.0", "id": 44, "method": "workspace/workspaceFolders", "params": null}));
        while c.recv().is_some() {}
    });
    h.wait_ready();
    let deadline = Instant::now() + T;
    loop {
        let log = h.log.lock().unwrap();
        let answer = |id: Value| {
            log.iter()
                .find(|m| m["id"] == id && m.get("method").is_none())
                .cloned()
        };
        if let (Some(cfg), Some(_), Some(_), Some(_), Some(f)) = (
            answer(json!("cfg")),
            answer(json!(41)),
            answer(json!(42)),
            answer(json!(43)),
            answer(json!(44)),
        ) {
            assert_eq!(cfg["result"], json!([{"compileOnType": false}]));
            assert!(
                f["result"][0]["uri"]
                    .as_str()
                    .unwrap()
                    .starts_with("file://")
            );
            break;
        }
        drop(log);
        assert!(Instant::now() < deadline, "server requests not answered");
        thread::sleep(Duration::from_millis(5));
    }
    // Settings are sent once, after `initialized`, even though the server also asked.
    assert_eq!(h.sent("workspace/didChangeConfiguration").len(), 1);
}

fn watchdog_opts() -> Options {
    let mut o = opts();
    o.watchdog = crate::WatchdogPolicy {
        check_every: Duration::from_millis(20),
        progress_quiet: Duration::from_millis(400),
        timeouts: 3,
        loop_begins: 5,
        loop_window: Duration::from_secs(60),
        busy_for: Duration::from_millis(400),
        busy_share: 0.9,
    };
    o
}

fn wait_stuck(h: &Harness) -> String {
    match h.wait_for("stuck", |e| matches!(e, Event::Stuck { .. })) {
        Event::Stuck { reason } => reason,
        _ => unreachable!(),
    }
}

/// EXP-03: a server whose work in progress stops moving, and never exits, is reported
/// stuck (the restart policy never fires for it); it is reported moving again when its
/// progress resumes. Not restarted by the session.
#[test]
fn watchdog_reports_progress_that_stops_moving() {
    let h = harness(watchdog_opts(), |mut c, _| {
        c.handshake(json!({}));
        c.send(json!({"jsonrpc": "2.0", "method": "$/progress", "params": {"token": 1, "value": {"kind": "begin", "title": "Building app"}}}));
        // Hangs: no report, no end, for longer than the quiet bound.
        thread::sleep(Duration::from_millis(1200));
        c.send(json!({"jsonrpc": "2.0", "method": "$/progress", "params": {"token": 1, "value": {"kind": "report", "message": "compiling"}}}));
        while c.recv().is_some() {}
    });
    h.wait_ready();
    let reason = wait_stuck(&h);
    assert!(
        reason.contains("“Building app” has shown no progress"),
        "{reason}"
    );
    h.wait_for("unstuck", |e| matches!(e, Event::Unstuck));
    assert_eq!(
        h.launches.load(Ordering::SeqCst),
        1,
        "never restarted by the watchdog"
    );
}

/// EXP-03: requests that keep timing out (a hung engine behind a live process).
#[test]
fn watchdog_reports_a_server_that_stopped_answering() {
    let mut o = watchdog_opts();
    o.request_timeout = Duration::from_millis(60);
    let h = harness(o, |mut c, _| {
        c.handshake(json!({"textDocumentSync": 1, "hoverProvider": true}));
        while c.recv().is_some() {} // never answers
    });
    let p = h.path("hang.ex");
    h.session.open(&p, 1, TEXT);
    h.wait_ready();
    for _ in 0..3 {
        assert_eq!(
            h.session.hover(&p, 1, TextPos::new(0, 0)).wait(T),
            Err(LspError::Timeout)
        );
    }
    let reason = wait_stuck(&h);
    assert!(
        reason.contains("did not answer the last 3 requests"),
        "{reason}"
    );
}

/// EXP-03: the same work begun again and again with no edit (an indexer crash loop).
#[test]
fn watchdog_reports_a_build_loop_without_edits() {
    let h = harness(watchdog_opts(), |mut c, _| {
        c.handshake(json!({}));
        for i in 0..5 {
            c.send(json!({"jsonrpc": "2.0", "method": "$/progress", "params": {"token": i, "value": {"kind": "begin", "title": "Indexing"}}}));
            c.send(json!({"jsonrpc": "2.0", "method": "$/progress", "params": {"token": i, "value": {"kind": "end"}}}));
        }
        while c.recv().is_some() {}
    });
    h.wait_ready();
    let reason = wait_stuck(&h);
    assert!(reason.contains("started “Indexing” 5 times"), "{reason}");
}

/// EXP-03: a core kept busy with nothing in progress and nothing asked (the process tree's
/// CPU time; here a fake probe that grows as fast as the clock).
#[test]
fn watchdog_reports_a_busy_core_with_nothing_in_progress() {
    let t0 = Instant::now();
    let cpu: Arc<dyn Fn() -> Option<Duration> + Send + Sync> = Arc::new(move || Some(t0.elapsed()));
    let h = harness_cpu(watchdog_opts(), Some(cpu), |mut c, _| {
        c.handshake(json!({}));
        while c.recv().is_some() {}
    });
    h.wait_ready();
    let reason = wait_stuck(&h);
    assert!(reason.contains("% of a core busy"), "{reason}");
}

/// The default bounds do not fire on a normal session (no events in a quiet half second).
#[test]
fn watchdog_is_quiet_on_a_healthy_server() {
    let h = harness(opts(), |mut c, _| {
        c.handshake(json!({}));
        c.send(json!({"jsonrpc": "2.0", "method": "$/progress", "params": {"token": 1, "value": {"kind": "begin", "title": "Building app"}}}));
        c.send(json!({"jsonrpc": "2.0", "method": "$/progress", "params": {"token": 1, "value": {"kind": "end"}}}));
        while c.recv().is_some() {}
    });
    h.wait_ready();
    let deadline = Instant::now() + Duration::from_millis(500);
    while let Ok(e) = h
        .events
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
    {
        assert!(!matches!(e, Event::Stuck { .. }), "{e:?}");
    }
}

/// EXP-04: formatting edits that a server computed for its own, drifted copy of the
/// document (same version number) would garble the text. They are discarded with
/// `OutOfSync`, nothing is applied, and the document is sent to the server again. Main
/// returned the garbled text.
#[test]
fn formatting_from_a_drifted_copy_is_discarded_and_the_document_resent() {
    let h = harness(opts(), |mut c, _| {
        c.handshake(json!({"textDocumentSync": {"openClose": true, "change": 2}, "documentFormattingProvider": true}));
        let mut n = 0;
        while let Some(m) = c.recv() {
            if m["method"] != "textDocument/formatting" {
                continue;
            }
            n += 1;
            let line = |l: u32| json!({"start": {"line": l, "character": 0}, "end": {"line": l + 1, "character": 0}});
            if n == 1 {
                // Its copy had a line more at the top: it "reindents" what it thinks is
                // line 2 (`x + 1`), which is `def f(x) do` here.
                c.reply(&m, json!([{"range": line(1), "newText": "    x + 1\n"}]));
            } else {
                // A real formatting change: indentation only.
                c.reply(&m, json!([{"range": line(2), "newText": "    x + 1\n"}]));
            }
        }
    });
    let p = h.path("drift.ex");
    let text = "defmodule A do\n  def f(x) do\n      x + 1\n  end\nend\n";
    h.session.open(&p, 1, text);
    h.wait_ready();
    let r = h.session.format(&p, 1, FormatOptions::default()).wait(T);
    match r {
        Err(LspError::OutOfSync(why)) => assert!(why.contains("dropping `def`"), "{why}"),
        other => panic!("garbled text accepted: {other:?}"),
    }
    let deadline = Instant::now() + T;
    while h.sent("textDocument/didOpen").len() < 2 {
        assert!(Instant::now() < deadline, "document not sent again");
        thread::sleep(Duration::from_millis(5));
    }
    let resent = &h.sent("textDocument/didOpen")[1]["params"]["textDocument"];
    assert_eq!(resent["version"], 1);
    assert_eq!(resent["text"], text);
    assert_eq!(h.sent("textDocument/didClose").len(), 1);
    // A plausible answer still applies.
    let out = h
        .session
        .format(&p, 1, FormatOptions::default())
        .wait(T)
        .unwrap();
    assert_eq!(
        out.as_deref(),
        Some("defmodule A do\n  def f(x) do\n    x + 1\n  end\nend\n")
    );
}

/// EXP-02: Expert 0.2.6 answers completion and hover wrongly after non-ASCII text on the
/// line (expert-lsp/expert#1068, #1021). The client's side is right: with UTF-16
/// negotiated, the request's column counts `é` as one unit and an emoji as two, and the
/// ranges in the answers convert back to the byte columns of the same text.
#[test]
fn completion_and_hover_positions_after_non_ascii_are_utf16() {
    let h = harness(opts(), |mut c, _| {
        c.handshake(json!({"textDocumentSync": {"openClose": true, "change": 2}, "completionProvider": {}, "hoverProvider": true}));
        let r = |l: u32, c0: u32, c1: u32| json!({"start": {"line": l, "character": c0}, "end": {"line": l, "character": c1}});
        while let Some(m) = c.recv() {
            let pos = m["params"]["position"].clone();
            let (l, ch) = (
                pos["line"].as_u64().unwrap_or(0) as u32,
                pos["character"].as_u64().unwrap_or(0) as u32,
            );
            match m["method"].as_str() {
                // Echo the position back as the range of the word before it (`ra`).
                Some("textDocument/completion") => c.reply(&m, json!({"isIncomplete": false, "items": [
                    {"label": "random/0", "textEdit": {"range": r(l, ch - 2, ch), "newText": "random()"},
                     "detail": format!("{l}:{ch}")}]})),
                Some("textDocument/hover") => c.reply(&m, json!({"contents": {"kind": "markdown", "value": format!("{l}:{ch}")},
                    "range": r(l, ch - 2, ch)})),
                _ => {}
            }
        }
    });
    let p = h.path("u.ex");
    // Byte columns at the end of each line: 19 and 21; UTF-16 columns: 18 and 19.
    let text = "x = \"é\" <> Enum.ra\ny = \"😀\" <> Enum.ra\n";
    h.session.open(&p, 1, text);
    assert_eq!(h.wait_ready().position_encoding, PositionEncoding::Utf16);
    for (line, byte, utf16) in [(0, 19, 18), (1, 21, 19)] {
        let c = h
            .session
            .completion(&p, 1, TextPos::new(line, byte), CompletionTrigger::Invoked)
            .wait(T)
            .unwrap();
        let item = &c.items[0];
        assert_eq!(
            item.detail.as_deref(),
            Some(format!("{line}:{utf16}").as_str())
        );
        assert_eq!(
            item.replace,
            Some(TextRange {
                start: TextPos::new(line, byte - 2),
                end: TextPos::new(line, byte)
            })
        );
        let hover = h
            .session
            .hover(&p, 1, TextPos::new(line, byte))
            .wait(T)
            .unwrap()
            .unwrap();
        assert_eq!(hover.markdown, format!("{line}:{utf16}"));
        assert_eq!(
            hover.range,
            Some(TextRange {
                start: TextPos::new(line, byte - 2),
                end: TextPos::new(line, byte)
            })
        );
    }
}

/// ZED-09: quitting while Expert never answers `shutdown` and its process ignores
/// SIGTERM. The session gives up on the answer, kills the tree and finishes well inside the
/// 5 s the app's quit waits (`ProjectServices`' `on_app_quit`), and nothing is left running.
#[cfg(unix)]
#[test]
fn stop_is_bounded_when_the_server_ignores_shutdown_and_sigterm() {
    let sup = ide_proc::Supervisor::new();
    let pid = Arc::new(AtomicU32::new(0));
    let (spawn_sup, spawn_pid) = (sup.clone(), pid.clone());
    let log = Arc::new(Mutex::new(Vec::new()));
    let (mut session, events) = Session::start_with(
        Box::new(FakeLauncher {
            body: Arc::new(|mut c: Conn, _| {
                c.handshake(json!({"textDocumentSync": 1}));
                while c.recv().is_some() {} // never answers, not even shutdown
            }),
            launches: Arc::new(AtomicU32::new(0)),
            log: log.clone(),
            cpu: None,
            process: Some(Arc::new(move || {
                let spec = ide_proc::CommandSpec::new("/bin/sh").arg("-c").arg(
                    "trap '' TERM HUP INT; sleep 120 & trap '' TERM; while :; do sleep 1; done",
                );
                let p = spawn_sup.spawn(&spec).unwrap();
                spawn_pid.store(p.pid(), Ordering::SeqCst);
                p
            })),
            lock_dir: None,
        }),
        std::env::temp_dir().join("ide-lsp-fake"),
        opts(),
    )
    .unwrap();
    let root = std::env::temp_dir().join("ide-lsp-fake");
    session.open(uri::normalize(&root.join("q.ex")), 1, TEXT);
    let deadline = Instant::now() + T;
    loop {
        match events.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(Event::Status(Status::Ready(_))) => break,
            Ok(_) => {}
            Err(_) => panic!("never ready"),
        }
    }
    let pid = pid.load(Ordering::SeqCst);
    assert!(pid > 0);
    // Let the shell set its traps and start the background sleep.
    thread::sleep(Duration::from_millis(200));
    let t0 = Instant::now();
    assert!(
        session.stop_and_wait(Duration::from_secs(5)),
        "the session did not finish"
    );
    let took = t0.elapsed();
    eprintln!("stopped in {took:?}");
    assert!(took < Duration::from_millis(4500), "{took:?}");
    assert!(
        log.lock()
            .unwrap()
            .iter()
            .any(|m| m["method"] == "shutdown"),
        "shutdown was asked for"
    );
    // The root and its background sleep are gone: `kill -0` finds no one in its group.
    let gone = Instant::now() + Duration::from_secs(2);
    let group_alive = || {
        std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg("kill -0 -- -\"$1\" 2>/dev/null")
            .arg("sh")
            .arg(pid.to_string())
            .status()
            .is_ok_and(|s| s.success())
    };
    while group_alive() {
        assert!(
            Instant::now() < gone,
            "the server's process group is still alive"
        );
        thread::sleep(Duration::from_millis(20));
    }
}

/// The progress Expert reports around its engine node's start (`[app] Starting engine
/// node`), begun and ended by the fake server.
fn engine_node_progress(c: &mut Conn, token: &str, done: bool) {
    let value = if done {
        json!({"kind": "end", "message": "Engine node started"})
    } else {
        json!({"kind": "begin", "title": "[app] Starting engine node"})
    };
    c.send(json!({"jsonrpc": "2.0", "method": "$/progress",
                  "params": {"token": token, "value": value}}));
}

fn lock_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ide-lsp-engine-lock-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

/// ADR 1232: two sessions on one Expert cache folder start their engines in turn. The
/// second is not spawned (and says it waits) until the first's engine node has started.
#[test]
fn a_second_session_on_the_cache_folder_waits_for_the_first_engine() {
    let dir = lock_dir("turns");
    let (go_tx, go_rx) = mpsc::channel::<()>();
    let go_rx = Arc::new(Mutex::new(go_rx));
    let first = harness_with(opts(), None, Some(dir.clone()), move |mut c, _| {
        c.handshake(json!({"textDocumentSync": 1}));
        engine_node_progress(&mut c, "e1", false);
        let _ = go_rx.lock().unwrap().recv_timeout(T);
        engine_node_progress(&mut c, "e1", true);
        while c.recv().is_some() {}
    });
    first.wait_ready();
    let second = harness_with(opts(), None, Some(dir.clone()), |mut c, _| {
        c.handshake(json!({"textDocumentSync": 1}));
        while c.recv().is_some() {}
    });
    second.wait_for("the second session waits", |e| {
        matches!(e, Event::EngineWaiting)
    });
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(
        second.launches.load(Ordering::SeqCst),
        0,
        "spawned while the first held the lock"
    );
    go_tx.send(()).unwrap();
    second.wait_ready();
    assert_eq!(second.launches.load(Ordering::SeqCst), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

/// ADR 1232: Expert's log says its engine failed: the session reports it (the status must
/// not stay "ready"), once, and lets the lock go for the next session.
#[test]
fn an_engine_failure_in_the_log_is_reported_and_frees_the_lock() {
    let dir = lock_dir("failed");
    let first = harness_with(opts(), None, Some(dir.clone()), |mut c, _| {
        c.handshake(json!({"textDocumentSync": 1}));
        for _ in 0..2 {
            c.send(json!({"jsonrpc": "2.0", "method": "window/logMessage", "params": {
                "type": 1,
                "message": "12:26:30.240 [error] Failed to start project node for app: {:shutdown, …}"
            }}));
        }
        while c.recv().is_some() {}
    });
    first.wait_ready();
    let e = first.wait_for("the engine failure", |e| {
        matches!(e, Event::EngineFailed { .. })
    });
    let Event::EngineFailed { reason } = e else {
        unreachable!()
    };
    assert!(
        reason.contains("Failed to start project node for app"),
        "{reason}"
    );
    let second = harness_with(opts(), None, Some(dir.clone()), |mut c, _| {
        c.handshake(json!({"textDocumentSync": 1}));
        while c.recv().is_some() {}
    });
    second.wait_ready();
    // Reported once per process.
    std::thread::sleep(Duration::from_millis(200));
    let again = first
        .events
        .try_iter()
        .filter(|e| matches!(e, Event::EngineFailed { .. }))
        .count();
    assert_eq!(again, 0);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Engine lock times short enough for a test (ADR 1260).
fn quick_engine() -> Options {
    let mut o = opts();
    o.engine.quiet_max = Duration::from_millis(600);
    o.engine.check_every = Duration::from_millis(100);
    o.engine.settle = Duration::from_millis(150);
    o
}

fn engine_report(c: &mut Conn, token: &str) {
    c.send(json!({"jsonrpc": "2.0", "method": "$/progress",
                  "params": {"token": token, "value": {"kind": "report", "message": "…"}}}));
}

fn engine_log(c: &mut Conn, message: &str) {
    c.send(json!({"jsonrpc": "2.0", "method": "window/logMessage",
                  "params": {"type": 1, "message": message}}));
}

/// A session that has not launched within `for_` and is waiting for the lock.
fn assert_waits(h: &Harness, for_: Duration, what: &str) {
    h.wait_for("the second session waits", |e| {
        matches!(e, Event::EngineWaiting)
    });
    thread::sleep(for_);
    assert_eq!(h.launches.load(Ordering::SeqCst), 0, "{what}");
}

/// ADR 1260: a start that hangs (no progress, its processes idle) while Expert stays alive
/// lets the lock go after its quiet time, so other windows do not wait 10 minutes.
#[test]
fn a_hung_engine_start_lets_the_lock_go() {
    let dir = lock_dir("hung");
    let idle: Arc<dyn Fn() -> Option<Duration> + Send + Sync> =
        Arc::new(|| Some(Duration::from_secs(3)));
    let first = harness_with(quick_engine(), Some(idle), Some(dir.clone()), |mut c, _| {
        c.handshake(json!({"textDocumentSync": 1}));
        engine_node_progress(&mut c, "e1", false);
        // Never ends.
        while c.recv().is_some() {}
    });
    first.wait_ready();
    let t0 = Instant::now();
    let second = harness_with(quick_engine(), None, Some(dir.clone()), |mut c, _| {
        c.handshake(json!({"textDocumentSync": 1}));
        while c.recv().is_some() {}
    });
    second.wait_ready();
    assert!(t0.elapsed() < Duration::from_secs(4), "{:?}", t0.elapsed());
    let _ = std::fs::remove_dir_all(&dir);
}

/// ADR 1260: a start that is working keeps the lock past the quiet time: its processes
/// are busy (a cold build, silent), or it reports progress.
#[test]
fn a_working_engine_start_keeps_the_lock() {
    for busy_cpu in [true, false] {
        let dir = lock_dir(if busy_cpu { "busy" } else { "reports" });
        let ticks = Arc::new(AtomicU32::new(0));
        let cpu: Option<Arc<dyn Fn() -> Option<Duration> + Send + Sync>> = busy_cpu.then(|| {
            let ticks = ticks.clone();
            Arc::new(move || {
                // A tenth of a second of CPU per sample (every 100 ms): a busy build.
                let n = ticks.fetch_add(1, Ordering::SeqCst);
                Some(Duration::from_millis(100) * n)
            }) as Arc<dyn Fn() -> Option<Duration> + Send + Sync>
        });
        let (go_tx, go_rx) = mpsc::channel::<()>();
        let go_rx = Arc::new(Mutex::new(go_rx));
        let first = harness_with(quick_engine(), cpu, Some(dir.clone()), move |mut c, _| {
            c.handshake(json!({"textDocumentSync": 1}));
            engine_node_progress(&mut c, "e1", false);
            let rx = go_rx.lock().unwrap();
            loop {
                match rx.recv_timeout(Duration::from_millis(200)) {
                    Ok(()) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) if !busy_cpu => {
                        engine_report(&mut c, "e1")
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(_) => return,
                }
            }
            engine_node_progress(&mut c, "e1", true);
            while c.recv().is_some() {}
        });
        first.wait_ready();
        let second = harness_with(quick_engine(), None, Some(dir.clone()), |mut c, _| {
            c.handshake(json!({"textDocumentSync": 1}));
            while c.recv().is_some() {}
        });
        assert_waits(
            &second,
            Duration::from_millis(1500),
            "a working start lost the lock",
        );
        go_tx.send(()).unwrap();
        second.wait_ready();
        drop(first);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// ADR 1260: Expert 0.2.6 starts its engine node again by itself when the node goes down
/// (`XPExpert.Project.Node`, `{:nodedown, _}`): that start takes the lock again, so another
/// window's start waits for it.
#[test]
fn an_engine_restart_in_the_same_expert_takes_the_lock_again() {
    let dir = lock_dir("again");
    let (go_tx, go_rx) = mpsc::channel::<u32>();
    let go_rx = Arc::new(Mutex::new(go_rx));
    let first = harness_with(quick_engine(), None, Some(dir.clone()), move |mut c, _| {
        c.handshake(json!({"textDocumentSync": 1}));
        engine_node_progress(&mut c, "e1", false);
        engine_node_progress(&mut c, "e1", true);
        let rx = go_rx.lock().unwrap();
        // The node went down: a new start.
        let _ = rx.recv_timeout(T);
        engine_node_progress(&mut c, "e2", false);
        loop {
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(_) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => engine_report(&mut c, "e2"),
                Err(_) => return,
            }
        }
        engine_node_progress(&mut c, "e2", true);
        while c.recv().is_some() {}
    });
    first.wait_ready();
    first.wait_for(
        "the first start ends",
        |e| matches!(e, Event::Progress(p) if p.token == "e1" && p.done),
    );
    go_tx.send(1).unwrap();
    first.wait_for(
        "the restart begins",
        |e| matches!(e, Event::Progress(p) if p.token == "e2" && !p.done),
    );
    let second = harness_with(quick_engine(), None, Some(dir.clone()), |mut c, _| {
        c.handshake(json!({"textDocumentSync": 1}));
        while c.recv().is_some() {}
    });
    assert_waits(
        &second,
        Duration::from_millis(800),
        "spawned while the first Expert restarted its engine",
    );
    go_tx.send(2).unwrap();
    second.wait_ready();
    let _ = std::fs::remove_dir_all(&dir);
}

/// ADR 1261: after a failed engine, a later engine start in the same Expert with no failure
/// line says the engine runs again; one followed by a failure line (Expert logs "Failed to
/// start project node" just after the start's progress ends) does not, and is not reported
/// twice.
#[test]
fn a_failed_engine_that_starts_again_is_reported_running() {
    let (go_tx, go_rx) = mpsc::channel::<u32>();
    let go_rx = Arc::new(Mutex::new(go_rx));
    let h = harness_with(quick_engine(), None, None, move |mut c, _| {
        c.handshake(json!({"textDocumentSync": 1}));
        engine_node_progress(&mut c, "e1", false);
        engine_log(&mut c, "[error] Engine build script exited with status: 1");
        engine_node_progress(&mut c, "e1", true);
        let rx = go_rx.lock().unwrap();
        while let Ok(n) = rx.recv_timeout(T) {
            let token = format!("e{n}");
            engine_node_progress(&mut c, &token, false);
            engine_node_progress(&mut c, &token, true);
            if n == 2 {
                engine_log(
                    &mut c,
                    "[error] Failed to start project node for app: {:shutdown, …}",
                );
            }
        }
    });
    h.wait_ready();
    h.wait_for("the engine failure", |e| {
        matches!(e, Event::EngineFailed { .. })
    });
    // A start whose failure line follows its end: still failed, reported once.
    go_tx.send(2).unwrap();
    h.wait_for(
        "the second start ends",
        |e| matches!(e, Event::Progress(p) if p.token == "e2" && p.done),
    );
    thread::sleep(Duration::from_millis(600));
    let seen: Vec<Event> = h.events.try_iter().collect();
    assert!(
        !seen
            .iter()
            .any(|e| matches!(e, Event::EngineRecovered | Event::EngineFailed { .. })),
        "{seen:?}"
    );
    // A clean start: the engine runs again.
    go_tx.send(3).unwrap();
    h.wait_for("the engine runs again", |e| {
        matches!(e, Event::EngineRecovered)
    });
    drop(go_tx);
}

/// ADR 1281 (finding 3 of the review of batches X and Y): after a failed engine, Expert
/// starts its engine again and takes the lock again (ADR 1260); when that start fails too,
/// the lock goes at once, though the failure is not reported a second time. Before, the
/// second failure returned early and the lock stayed until the quiet time.
#[test]
fn a_second_failed_engine_start_lets_the_retaken_lock_go() {
    let dir = lock_dir("failed-again");
    let o = || {
        let mut o = opts();
        // Long enough that only the failure can let the lock go within the test.
        o.engine.quiet_max = Duration::from_secs(30);
        o.engine.check_every = Duration::from_millis(100);
        o
    };
    let (go_tx, go_rx) = mpsc::channel::<()>();
    let go_rx = Arc::new(Mutex::new(go_rx));
    let first = harness_with(o(), None, Some(dir.clone()), move |mut c, _| {
        c.handshake(json!({"textDocumentSync": 1}));
        engine_node_progress(&mut c, "e1", false);
        engine_log(&mut c, "[error] Engine build script exited with status: 1");
        engine_node_progress(&mut c, "e1", true);
        let _ = go_rx.lock().unwrap().recv_timeout(T);
        // The restart: begins, fails, and its progress never ends.
        engine_node_progress(&mut c, "e2", false);
        engine_log(&mut c, "[error] Engine build script exited with status: 1");
        while c.recv().is_some() {}
    });
    first.wait_ready();
    first.wait_for("the engine failure", |e| {
        matches!(e, Event::EngineFailed { .. })
    });
    first.wait_for(
        "the first start ends",
        |e| matches!(e, Event::Progress(p) if p.token == "e1" && p.done),
    );
    go_tx.send(()).unwrap();
    first.wait_for(
        "the restart begins",
        |e| matches!(e, Event::Progress(p) if p.token == "e2" && !p.done),
    );
    // Let the failure line after the restart's begin arrive.
    thread::sleep(Duration::from_millis(300));
    let t0 = Instant::now();
    let second = harness_with(o(), None, Some(dir.clone()), |mut c, _| {
        c.handshake(json!({"textDocumentSync": 1}));
        while c.recv().is_some() {}
    });
    second.wait_ready();
    assert!(t0.elapsed() < Duration::from_secs(3), "{:?}", t0.elapsed());
    let again = first
        .events
        .try_iter()
        .filter(|e| matches!(e, Event::EngineFailed { .. }))
        .count();
    assert_eq!(again, 0, "the second failure was reported again");
    let _ = std::fs::remove_dir_all(&dir);
}
