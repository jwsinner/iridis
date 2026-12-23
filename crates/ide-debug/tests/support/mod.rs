//! Test support: ETF terms built in Rust, and a fake runtime helper on the real channel
//! (`ide_runtime::channel::client::TestClient`) that answers like the debug engine.

#![allow(dead_code, clippy::disallowed_macros, clippy::disallowed_types)] // HOT-OK: tests

use std::thread::JoinHandle;
use std::time::Duration;

use ide_runtime::channel::client::{ClientOptions, TestClient};
use ide_runtime::channel::{Encoding, Flags, Kind};
use ide_runtime::helper::term::EtfWriter;
use ide_runtime::helper::{
    CAP_DEBUG, CAP_INCREMENTAL, CAP_NODE_EVENTS, CAP_PROCESSES, CAP_SOURCE, CAP_STATE,
    CAP_STATE_PATH, PROTOCOL, PROTOCOL_VERSION, RuntimeListener, RuntimeSession,
};

pub const NODE: &str = "nonode@nohost";

/// An Erlang term.
#[derive(Clone, Debug)]
pub enum T {
    A(String),
    I(i64),
    B(Vec<u8>),
    P(u32),
    Tu(Vec<T>),
    L(Vec<T>),
    M(Vec<(String, T)>),
}

pub fn a(s: &str) -> T {
    T::A(s.into())
}

pub fn b(s: &str) -> T {
    T::B(s.as_bytes().to_vec())
}

pub fn m(kv: Vec<(&str, T)>) -> T {
    T::M(kv.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

pub fn enc(t: &T) -> Vec<u8> {
    let mut w = EtfWriter::new();
    put(&mut w, t);
    w.finish()
}

fn put(w: &mut EtfWriter, t: &T) {
    match t {
        T::A(s) => {
            w.atom(s);
        }
        T::I(i) => {
            w.int(*i);
        }
        T::B(b) => {
            w.binary(b);
        }
        T::P(id) => {
            w.pid(NODE, *id, 0, 0);
        }
        T::Tu(es) => {
            w.tuple(es.len() as u8);
            for e in es {
                put(w, e);
            }
        }
        T::L(es) => {
            w.list(es.len() as u32);
            for e in es {
                put(w, e);
            }
            if !es.is_empty() {
                w.nil();
            }
        }
        T::M(kv) => {
            w.map(kv.len() as u32);
            for (k, v) in kv {
                w.atom(k);
                put(w, v);
            }
        }
    }
}

pub fn now_ns() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos() as i64
}

pub fn mfa(module: &str, f: &str, arity: i64) -> T {
    T::Tu(vec![a(module), a(f), T::I(arity)])
}

/// A breakpoint as the engine reports it.
pub fn bp(module: &str, requested: i64, line: Option<i64>, status: &str) -> T {
    m(vec![
        ("module", a(module)),
        ("requested_line", T::I(requested)),
        ("line", line.map_or(a("undefined"), T::I)),
        ("status", a(status)),
        (
            "reason",
            if status == "unverified" {
                a("not_in_function")
            } else {
                a("undefined")
            },
        ),
        ("functions", T::L(vec![T::Tu(vec![a("index"), T::I(2)])])),
        ("scope", a("any")),
        ("hits", T::I(0)),
        ("set_us", T::I(120)),
    ])
}

/// A STOPPED event of `pid` at `module`:`line` with `nframes` frames and `nvars` variables.
pub fn stopped(pid: u32, module: &str, line: i64, nframes: usize, nvars: usize) -> T {
    let vars: Vec<T> = (0..nvars)
        .map(|i| {
            m(vec![
                ("name", b(&format!("v{i}"))),
                ("value", b(&format!("%{{n: {i}}}"))),
                ("slot", T::Tu(vec![a("x"), T::I(i as i64)])),
                ("rebound", T::I(0)),
            ])
        })
        .collect();
    let frames: Vec<T> = (0..nframes)
        .map(|i| {
            let mut kv = vec![
                ("frame", T::I(i as i64)),
                ("mfa", mfa(module, "index", 2)),
                ("line", T::I(line)),
                (
                    "file",
                    b("/src/lib/shop_web/controllers/product_controller.ex"),
                ),
            ];
            if i == 0 {
                kv.push(("vars", T::L(vars.clone())));
            }
            m(kv)
        })
        .collect();
    m(vec![
        ("pid", T::P(pid)),
        ("mfa", mfa(module, "index", 2)),
        ("line", T::I(line)),
        ("reason", a("breakpoint")),
        ("t_hit", T::I(now_ns())),
        (
            "breakpoint",
            m(vec![("module", a(module)), ("line", T::I(line))]),
        ),
        ("registered_name", a("undefined")),
        ("message_queue_len", T::I(0)),
        ("frames", T::L(frames)),
        ("frames_omitted", T::I(0)),
        ("approximate", a("false")),
        ("t_sent", T::I(now_ns())),
    ])
}

pub fn debug_info(paused: Vec<T>) -> T {
    m(vec![
        ("schema", T::I(1)),
        ("guard", T::P(40)),
        ("agent", T::P(41)),
        ("started_ms", T::I(0)),
        ("otp_release", b("29")),
        ("breakpoints", T::L(vec![])),
        ("modules", T::L(vec![])),
        ("pending", T::L(vec![])),
        ("paused", T::L(paused)),
        ("hits", T::I(0)),
        ("filtered", T::I(0)),
    ])
}

fn node_info() -> Vec<u8> {
    enc(&m(vec![
        ("schema", T::I(1)),
        ("helper_vsn", b("0.2.0")),
        ("node", a(NODE)),
        ("alive", a("false")),
        ("dist", m(vec![])),
        ("otp_release", b("29")),
        ("erts_vsn", b("16.0")),
        ("elixir_vsn", b("1.20.5")),
        ("uptime_ms", T::I(1000)),
        ("system_time_ms", T::I(0)),
        ("os_pid", b("4242")),
        ("process_count", T::I(100)),
        ("process_limit", T::I(1_048_576)),
    ]))
}

/// The fake helper's side of one connection.
pub struct Fake {
    pub c: TestClient,
}

/// A request the host sent.
#[derive(Debug)]
pub struct Req {
    pub id: u32,
    pub method: u16,
    pub payload: Vec<u8>,
}

impl Fake {
    /// The next REQUEST (skipping CANCELs and events); `None` when the host closed.
    pub fn req(&mut self) -> Option<Req> {
        loop {
            let h = self.c.recv_timeout(Duration::from_secs(20)).ok()??;
            if h.kind == Kind::Request {
                return Some(Req {
                    id: h.id,
                    method: h.method,
                    payload: self.c.payload().to_vec(),
                });
            }
        }
    }

    /// The next REQUEST if one comes within `within` (skipping CANCELs and events).
    pub fn req_within(&mut self, within: Duration) -> Option<Req> {
        let end = std::time::Instant::now() + within;
        loop {
            let left = end.saturating_duration_since(std::time::Instant::now());
            let h = self.c.recv_timeout(left).ok()??;
            if h.kind == Kind::Request {
                return Some(Req {
                    id: h.id,
                    method: h.method,
                    payload: self.c.payload().to_vec(),
                });
            }
        }
    }

    /// The next REQUEST, which must be `method`.
    pub fn expect(&mut self, method: u16) -> Req {
        let r = self.req().expect("a request");
        assert_eq!(r.method, method, "{r:?}");
        r
    }

    pub fn ok(&mut self, id: u32, t: &T) {
        self.c.respond(id, Flags::NONE, &enc(t)).unwrap();
    }

    pub fn event(&mut self, method: u16, t: &T) {
        self.c.event(method, &enc(t)).unwrap();
    }
}

/// A listener with a fake helper that answered the host's INFO: the host's session and
/// the fake's end.
pub fn attach_with(listener: RuntimeListener, caps: u64) -> (RuntimeSession, Fake) {
    let [(_, port), (_, token)] = listener.env_vars();
    let fake: JoinHandle<Fake> = std::thread::spawn(move || {
        let opts = ClientOptions {
            protocol: PROTOCOL,
            protocol_version: PROTOCOL_VERSION,
            capabilities: caps,
            encoding: Encoding::ETF,
            agent: "fake_helper/0 OTP-29".into(),
            ..ClientOptions::default()
        };
        let c = TestClient::connect(port.parse().unwrap(), &token, &opts).unwrap();
        let mut f = Fake { c };
        let r = f.req().expect("INFO");
        assert_eq!(r.method, 0x0101);
        let info = node_info();
        f.c.respond(r.id, Flags::NONE, &info).unwrap();
        f
    });
    let s = listener.accept(Duration::from_secs(20)).expect("attach");
    (s, fake.join().unwrap())
}

pub const ALL_CAPS: u64 = CAP_NODE_EVENTS
    | CAP_STATE
    | CAP_PROCESSES
    | CAP_INCREMENTAL
    | CAP_SOURCE
    | CAP_STATE_PATH
    | CAP_DEBUG;

pub fn attach() -> (RuntimeSession, Fake) {
    attach_with(RuntimeListener::bind().unwrap(), ALL_CAPS & !CAP_SOURCE)
}
