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
            process: None,
        })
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
    let log = Arc::new(Mutex::new(Vec::new()));
    let launches = Arc::new(AtomicU32::new(0));
    let root = std::env::temp_dir().join("ide-lsp-fake");
    let (session, events) = Session::start_with(
        Box::new(FakeLauncher {
            body: Arc::new(body),
            launches: launches.clone(),
            log: log.clone(),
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
