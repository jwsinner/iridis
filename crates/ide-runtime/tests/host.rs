//! Host-side behaviour over real loopback sockets, with the Rust test client standing in for
//! the Erlang helper: authentication, handshake, requests, cancellation, timeouts, markers,
//! detach, reconnect and protocol violations (A-11a acceptance).

// HOT-OK: test code, not a hot path.
#![allow(clippy::disallowed_macros)]

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddrV4, TcpStream};
use std::thread;
use std::time::{Duration, Instant};

use ide_runtime::channel::client::{ClientOptions, TestClient, hello_frame};
use ide_runtime::channel::frame::{self, Header};
use ide_runtime::channel::{
    ChannelConfig, ChannelError, CloseReason, Encoding, ErrorCode, Flags, HandshakeError, Incoming,
    Kind, Listener, Overflow, PriorityLane, ProtocolError, RemoteError, Side, Token,
};

const T: Duration = Duration::from_secs(5);

fn listener(cfg: ChannelConfig) -> (Listener, u16, String) {
    let l = Listener::bind(cfg).unwrap();
    let [(pv, port), (tv, token)] = l.env_vars();
    assert_eq!(pv, "IRIDIS_CHANNEL_PORT");
    assert_eq!(tv, "IRIDIS_CHANNEL_TOKEN");
    let p = port.parse().unwrap();
    (l, p, token)
}

fn connect(port: u16, token: &str) -> TestClient {
    TestClient::connect(port, token, &ClientOptions::default()).unwrap()
}

/// Reads until the host closes the socket; returns all bytes received.
fn read_to_close(mut s: &TcpStream, within: Duration) -> (Vec<u8>, Duration) {
    let start = Instant::now();
    s.set_read_timeout(Some(within)).unwrap();
    let mut all = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match s.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => all.extend_from_slice(&buf[..n]),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
                ) =>
            {
                break;
            }
            Err(e) => panic!("socket not closed by host within {within:?}: {e}"),
        }
    }
    (all, start.elapsed())
}

fn raw(port: u16) -> TcpStream {
    TcpStream::connect(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port)).unwrap()
}

#[test]
fn handshake_reports_session_generation_and_limits() {
    let cfg = ChannelConfig {
        capabilities: 0b1010,
        protocol: 3,
        ..ChannelConfig::default()
    };
    let (l, port, token) = listener(cfg);
    let opts = ClientOptions {
        protocol: 3,
        capabilities: 0b0110,
        encoding: Encoding::ETF,
        agent: "iridis_helper/0.1 OTP-27".into(),
        max_payload: 4096,
        ..ClientOptions::default()
    };
    let client = TestClient::connect(port, &token, &opts).unwrap();
    let conn = l.accept(T).unwrap();
    let w = client.welcome();
    assert_eq!(w.version, 1);
    assert_eq!(w.generation, 1);
    assert_eq!(w.session_id, l.session_id());
    assert_eq!(w.capabilities, 0b0010);
    assert_eq!(w.max_payload, 2 * 1024 * 1024);
    assert_eq!(conn.peer().agent, "iridis_helper/0.1 OTP-27");
    assert_eq!(conn.peer().encoding, Encoding::ETF);
    assert_eq!(conn.generation(), 1);
    assert_eq!(l.generation(), 1);
    assert_ne!(w.reconnect_token.as_str(), token);
    // The host honours the child's max payload.
    assert!(matches!(
        conn.notify(1, &[0; 4097]),
        Err(ChannelError::TooLarge {
            len: 4097,
            max: 4096
        })
    ));
}

#[test]
fn connect_from_environment() {
    let cfg = ChannelConfig {
        env_prefix: "IRIDIS_A11A_TEST",
        ..ChannelConfig::default()
    };
    let l = Listener::bind(cfg).unwrap();
    let [(pv, pval), (tv, tval)] = l.env_vars();
    assert_eq!(
        (pv.as_str(), tv.as_str()),
        ("IRIDIS_A11A_TEST_PORT", "IRIDIS_A11A_TEST_TOKEN")
    );
    // SAFETY: this test binary sets no other variables with this prefix and the variables
    // are read below on this thread; no concurrent reader of these names exists.
    unsafe {
        std::env::set_var(&pv, &pval);
        std::env::set_var(&tv, &tval);
    }
    let c = TestClient::connect_env("IRIDIS_A11A_TEST", &ClientOptions::default()).unwrap();
    assert_eq!(c.welcome().generation, 1);
    l.accept(T).unwrap();
}

#[test]
fn unauthenticated_client_is_dropped_after_auth_timeout() {
    let cfg = ChannelConfig {
        auth_timeout: Duration::from_millis(300),
        ..Default::default()
    };
    let (l, port, token) = listener(cfg);
    let s = raw(port);
    let (bytes, took) = read_to_close(&s, Duration::from_secs(5));
    assert!(bytes.is_empty(), "no reply to unauthenticated peers");
    assert!(
        took >= Duration::from_millis(250) && took < Duration::from_secs(3),
        "{took:?}"
    );
    // A trickling peer cannot extend the window: one byte every 100 ms for 2 s. The host
    // must still close at the deadline (observed by a reader on a clone of the socket).
    let mut s = raw(port);
    let watcher = {
        let s = s.try_clone().unwrap();
        thread::spawn(move || read_to_close(&s, Duration::from_secs(10)).1)
    };
    let hello = hello_frame(
        Token::from_hex(&token).unwrap().as_bytes(),
        &Default::default(),
    );
    for b in &hello[..20] {
        if s.write_all(&[*b]).is_err() || watcher.is_finished() {
            break;
        }
        thread::sleep(Duration::from_millis(100));
    }
    let closed_after = watcher.join().unwrap();
    assert!(
        closed_after < Duration::from_millis(1500),
        "{closed_after:?}"
    );
    // The legitimate child still gets in afterwards with the untouched token.
    connect(port, &token);
    l.accept(T).unwrap();
}

#[test]
fn first_frame_other_than_hello_is_dropped() {
    let (l, port, token) = listener(ChannelConfig::default());
    let mut s = raw(port);
    let mut f = Vec::new();
    frame::encode_frame(&mut f, &Header::new(Kind::Event), b"hi").unwrap();
    s.write_all(&f).unwrap();
    let (bytes, _) = read_to_close(&s, T);
    assert!(bytes.is_empty());
    // Oversized pre-auth frame: dropped without buffering it.
    let mut s = raw(port);
    s.write_all(&(1u32 << 30).to_be_bytes()).unwrap();
    s.write_all(&[1; 16]).unwrap();
    let (bytes, _) = read_to_close(&s, T);
    assert!(bytes.is_empty());
    // Garbage.
    let mut s = raw(port);
    s.write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .unwrap();
    let (bytes, _) = read_to_close(&s, T);
    assert!(bytes.is_empty());
    connect(port, &token);
    l.accept(T).unwrap();
}

#[test]
fn wrong_token_is_dropped_without_reply() {
    let (l, port, token) = listener(ChannelConfig::default());
    let wrong = Token::generate().unwrap();
    let err = TestClient::connect(port, wrong.as_str(), &ClientOptions::default()).unwrap_err();
    assert!(
        matches!(err, ChannelError::Handshake(HandshakeError::NotWelcome)),
        "{err:?}"
    );
    // Off by one character.
    let mut near = token.clone().into_bytes();
    near[0] = if near[0] == b'0' { b'1' } else { b'0' };
    let near = String::from_utf8(near).unwrap();
    assert!(TestClient::connect(port, &near, &ClientOptions::default()).is_err());
    assert!(matches!(
        l.accept(Duration::from_millis(100)),
        Err(ChannelError::Timeout)
    ));
    connect(port, &token);
    l.accept(T).unwrap();
}

#[test]
fn token_is_single_use() {
    let (l, port, token) = listener(ChannelConfig::default());
    let first = connect(port, &token);
    let conn = l.accept(T).unwrap();
    let err = TestClient::connect(port, &token, &ClientOptions::default()).unwrap_err();
    assert!(matches!(err, ChannelError::Handshake(_)), "{err:?}");
    assert!(
        conn.is_current(),
        "a rejected reuse does not disturb the live connection"
    );
    // The reconnect token works once, then is dead too.
    let old_reconnect = first.reconnect_token().clone();
    let second = first.reconnect().unwrap();
    assert_eq!(second.welcome().generation, 2);
    assert!(TestClient::connect(port, old_reconnect.as_str(), &Default::default()).is_err());
}

#[test]
fn no_reconnect_when_disabled() {
    let cfg = ChannelConfig {
        allow_reconnect: false,
        ..Default::default()
    };
    let (l, port, token) = listener(cfg);
    let first = connect(port, &token);
    let _conn = l.accept(T).unwrap();
    assert!(first.reconnect().is_err());
}

#[test]
fn version_and_protocol_mismatch_get_structured_errors() {
    let cfg = ChannelConfig {
        protocol: 2,
        protocol_versions: (3, 4),
        ..Default::default()
    };
    let (l, port, token) = listener(cfg);
    let bad_version = ClientOptions {
        min_version: 2,
        max_version: 5,
        protocol: 2,
        protocol_version: 3,
        ..Default::default()
    };
    match TestClient::connect(port, &token, &bad_version).unwrap_err() {
        ChannelError::Remote(e) => assert_eq!(e.code, ErrorCode::UNSUPPORTED_VERSION),
        e => panic!("{e:?}"),
    }
    for opts in [
        ClientOptions {
            protocol: 1,
            protocol_version: 3,
            ..Default::default()
        },
        ClientOptions {
            protocol: 2,
            protocol_version: 5,
            ..Default::default()
        },
    ] {
        match TestClient::connect(port, &token, &opts).unwrap_err() {
            ChannelError::Remote(e) => assert_eq!(e.code, ErrorCode::UNSUPPORTED_PROTOCOL),
            e => panic!("{e:?}"),
        }
    }
    // Rejections do not consume the token.
    let ok = ClientOptions {
        protocol: 2,
        protocol_version: 4,
        ..Default::default()
    };
    TestClient::connect(port, &token, &ok).unwrap();
    l.accept(T).unwrap();
}

#[test]
fn events_requests_and_markers_flow_in_order() {
    let (l, port, token) = listener(ChannelConfig::default());
    let mut c = connect(port, &token);
    let conn = l.accept(T).unwrap();
    c.event(10, b"a").unwrap();
    c.send(Kind::Event, Flags::TRUNCATED, 11, 0, b"b...")
        .unwrap();
    c.dropped(10, 42).unwrap();
    c.request(5, 20, b"where?").unwrap();
    c.cancel(5).unwrap();

    match conn.recv().unwrap() {
        Incoming::Event(m) => {
            assert_eq!(
                (m.method, m.seq, m.truncated(), &m.payload[..]),
                (10, 1, false, &b"a"[..])
            );
            conn.recycle(m);
        }
        o => panic!("{o:?}"),
    }
    match conn.recv().unwrap() {
        Incoming::Event(m) => assert!(m.truncated() && m.method == 11 && m.seq == 2),
        o => panic!("{o:?}"),
    }
    assert_eq!(
        conn.recv().unwrap(),
        Incoming::Dropped {
            origin: Side::Peer,
            method: 10,
            count: 42
        }
    );
    let req = match conn.recv().unwrap() {
        Incoming::Request(m) => m,
        o => panic!("{o:?}"),
    };
    assert_eq!(
        (req.id, req.method, &req.payload[..]),
        (5, 20, &b"where?"[..])
    );
    assert_eq!(conn.recv().unwrap(), Incoming::Cancel { id: 5 });
    conn.respond_error(req.id, ErrorCode::CANCELLED, "cancelled", &[])
        .unwrap();
    let h = c.recv().unwrap().unwrap();
    assert_eq!((h.kind, h.id, h.seq), (Kind::Error, 5, 1));
    let e = RemoteError::decode(c.payload()).unwrap();
    assert_eq!(
        (e.code, e.message.as_str()),
        (ErrorCode::CANCELLED, "cancelled")
    );

    conn.notify(30, b"host event").unwrap();
    let h = c.recv().unwrap().unwrap();
    assert_eq!(
        (h.kind, h.method, h.seq, c.payload()),
        (Kind::Event, 30, 2, &b"host event"[..])
    );
}

#[test]
fn request_response_and_remote_error() {
    let (l, port, token) = listener(ChannelConfig::default());
    let mut c = connect(port, &token);
    let conn = l.accept(T).unwrap();
    let child = thread::spawn(move || {
        for _ in 0..2 {
            let h = c.recv().unwrap().unwrap();
            assert_eq!(h.kind, Kind::Request);
            if h.method == 1 {
                let mut reply = c.payload().to_vec();
                reply.reverse();
                c.respond(h.id, Flags::TRUNCATED, &reply).unwrap();
            } else {
                c.respond_error(h.id, ErrorCode::UNKNOWN_METHOD, "no such method")
                    .unwrap();
            }
        }
        c
    });
    let r = conn.request(1, b"abc", T).unwrap().wait().unwrap();
    assert_eq!(r.payload, b"cba");
    assert!(r.truncated());
    match conn.request(2, b"", T).unwrap().wait() {
        Err(ChannelError::Remote(e)) => {
            assert_eq!(
                (e.code, e.message.as_str()),
                (ErrorCode::UNKNOWN_METHOD, "no such method")
            )
        }
        r => panic!("{r:?}"),
    }
    child.join().unwrap();
}

#[test]
fn request_timeout_sends_cancel_and_keeps_slot_until_answered() {
    let cfg = ChannelConfig {
        max_in_flight: 1,
        ..Default::default()
    };
    let (l, port, token) = listener(cfg);
    let mut c = connect(port, &token);
    let conn = l.accept(T).unwrap();
    let start = Instant::now();
    let p = conn
        .request(7, b"slow", Duration::from_millis(200))
        .unwrap();
    let id = p.id();
    assert!(matches!(p.wait(), Err(ChannelError::Timeout)));
    assert!(start.elapsed() >= Duration::from_millis(190));
    let h = c.recv().unwrap().unwrap();
    assert_eq!((h.kind, h.id), (Kind::Request, id));
    let h = c.recv().unwrap().unwrap();
    assert_eq!((h.kind, h.id), (Kind::Cancel, id), "timeout sends CANCEL");
    // Unanswered: still counts against max_in_flight.
    assert!(matches!(conn.request(7, b"", T), Err(ChannelError::Busy)));
    // The child answers the cancelled request; the slot frees, the late answer is discarded.
    c.respond_error(id, ErrorCode::CANCELLED, "").unwrap();
    let deadline = Instant::now() + T;
    loop {
        match conn.request(8, b"", T) {
            Ok(p) => {
                let h = c.recv().unwrap().unwrap();
                assert_eq!((h.kind, h.method), (Kind::Request, 8));
                c.respond(h.id, Flags::NONE, b"ok").unwrap();
                assert_eq!(p.wait().unwrap().payload, b"ok");
                break;
            }
            Err(ChannelError::Busy) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(5))
            }
            Err(e) => panic!("{e:?}"),
        }
    }
}

#[test]
fn cancel_and_drop_send_cancel() {
    let (l, port, token) = listener(ChannelConfig::default());
    let mut c = connect(port, &token);
    let conn = l.accept(T).unwrap();
    let p = conn.request(1, b"", T).unwrap();
    let id1 = p.id();
    p.cancel();
    let q = conn.request(1, b"", T).unwrap();
    let id2 = q.id();
    drop(q);
    let mut seen = Vec::new();
    for _ in 0..4 {
        let h = c.recv().unwrap().unwrap();
        seen.push((h.kind, h.id));
    }
    assert_eq!(
        seen,
        [
            (Kind::Request, id1),
            (Kind::Cancel, id1),
            (Kind::Request, id2),
            (Kind::Cancel, id2)
        ]
    );
    let mut p = conn.request(1, b"", T).unwrap();
    assert!(p.poll().is_none());
    let h = c.recv().unwrap().unwrap();
    c.respond(h.id, Flags::NONE, b"x").unwrap();
    let deadline = Instant::now() + T;
    let r = loop {
        if let Some(r) = p.poll() {
            break r;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    };
    assert_eq!(r.unwrap().payload, b"x");
}

#[test]
fn reconnect_invalidates_stale_handles() {
    let (l, port, token) = listener(ChannelConfig::default());
    let c1 = connect(port, &token);
    let conn1 = l.accept(T).unwrap();
    let req1 = conn1.requester();
    let pending = conn1.request(1, b"never answered", T).unwrap();

    let mut c2 = c1.reconnect().unwrap();
    let conn2 = l.accept(T).unwrap();
    assert_eq!((conn2.generation(), l.generation()), (2, 2));
    assert_eq!(
        c2.welcome().session_id,
        l.session_id(),
        "session survives reconnects"
    );

    for r in [req1.notify(1, b""), conn1.notify(1, b"")] {
        match r {
            Err(ChannelError::Stale {
                generation: 1,
                current: 2,
            }) => {}
            r => panic!("{r:?}"),
        }
    }
    assert!(matches!(
        req1.request(1, b"", T),
        Err(ChannelError::Stale { .. })
    ));
    assert!(!req1.is_current());
    match pending.wait() {
        Err(ChannelError::Stale {
            generation: 1,
            current: 2,
        }) => {}
        r => panic!("{r:?}"),
    }
    assert_eq!(
        conn1.recv_timeout(T).unwrap(),
        Incoming::Closed(CloseReason::Superseded { by_generation: 2 })
    );
    // The old socket is closed; the new connection works.
    let mut c1 = c1;
    // The request sent before the reconnect may or may not have reached the old socket
    // before it was shut down; then the old socket is closed.
    let mut frames = 0;
    while let Some(h) = c1.recv_timeout(T).unwrap() {
        assert_eq!(h.kind, Kind::Request);
        frames += 1;
    }
    assert!(frames <= 1);
    conn2.notify(5, b"new").unwrap();
    let h = c2.recv().unwrap().unwrap();
    assert_eq!((h.kind, h.method, h.seq), (Kind::Event, 5, 1));
    assert!(conn2.is_current());
}

#[test]
fn host_detach_is_clean() {
    let (l, port, token) = listener(ChannelConfig::default());
    let mut c = connect(port, &token);
    let conn = l.accept(T).unwrap();
    let req = conn.requester();
    let pending = conn.request(1, b"", T).unwrap();
    let child = thread::spawn(move || {
        let mut kinds = Vec::new();
        while let Some(h) = c.recv().unwrap() {
            kinds.push(h.kind);
            if h.kind == Kind::Detach {
                assert_eq!(c.payload(), &7u16.to_be_bytes());
                c.respond_error(1, ErrorCode::CANCELLED, "detaching")
                    .unwrap();
                c.detach(0).unwrap();
            }
        }
        kinds
    });
    let reason = conn.detach(7, T).unwrap();
    assert_eq!(
        reason,
        CloseReason::Detached {
            by: Side::Host,
            reason: 0
        }
    );
    assert_eq!(child.join().unwrap(), [Kind::Request, Kind::Detach]);
    match pending.wait() {
        Err(ChannelError::Remote(e)) => assert_eq!(e.code, ErrorCode::CANCELLED),
        r => panic!("{r:?}"),
    }
    assert!(matches!(req.notify(1, b""), Err(ChannelError::Closed(_))));
}

#[test]
fn peer_detach_fails_pending_and_is_answered() {
    let (l, port, token) = listener(ChannelConfig::default());
    let mut c = connect(port, &token);
    let conn = l.accept(T).unwrap();
    let pending = conn.request(1, b"", T).unwrap();
    assert_eq!(c.recv().unwrap().unwrap().kind, Kind::Request);
    c.detach(3).unwrap();
    assert_eq!(
        conn.recv().unwrap(),
        Incoming::Closed(CloseReason::Detached {
            by: Side::Peer,
            reason: 3
        })
    );
    assert!(matches!(
        pending.wait(),
        Err(ChannelError::Closed(CloseReason::Detached { .. }))
    ));
    let h = c.recv().unwrap().unwrap();
    assert_eq!(h.kind, Kind::Detach, "host answers DETACH");
    assert!(c.recv().unwrap().is_none(), "then closes");
    assert!(matches!(conn.recv(), Err(ChannelError::Closed(_))));
}

#[test]
fn crash_is_reported_as_peer_closed() {
    // Orderly close: the child read everything, then its socket closes (FIN).
    let (l, port, token) = listener(ChannelConfig::default());
    let c = connect(port, &token);
    let conn = l.accept(T).unwrap();
    drop(c);
    assert_eq!(
        conn.recv().unwrap(),
        Incoming::Closed(CloseReason::PeerClosed)
    );
    assert_eq!(conn.stats().peer_close_error, None);
}

#[test]
fn crash_with_unread_data_is_reported_as_peer_closed() {
    // A child that dies with unread data in its socket makes the OS send RST, so the host
    // may read ConnectionReset instead of EOF; both mean the peer went away (ADR 0062 rev 1).
    let (l, port, token) = listener(ChannelConfig::default());
    let c = connect(port, &token);
    let conn = l.accept(T).unwrap();
    let pending = conn.request(1, b"unread", T).unwrap();
    // Make sure the request reached the child's receive buffer before it "crashes".
    c.stream().set_read_timeout(Some(T)).unwrap();
    let mut peek = [0u8; 1];
    assert_eq!(c.stream().peek(&mut peek).unwrap(), 1);
    drop(c);
    assert_eq!(
        conn.recv().unwrap(),
        Incoming::Closed(CloseReason::PeerClosed)
    );
    assert!(matches!(
        pending.wait(),
        Err(ChannelError::Closed(CloseReason::PeerClosed))
    ));
    assert!(matches!(
        conn.stats().peer_close_error,
        None | Some(std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted)
    ));
}

fn expect_violation(
    c: &mut TestClient,
    conn: &ide_runtime::channel::Connection,
    code: ErrorCode,
) -> ProtocolError {
    let h = c.recv_timeout(T).unwrap().expect("ERROR before close");
    assert_eq!((h.kind, h.id), (Kind::Error, 0));
    assert_eq!(RemoteError::decode(c.payload()).unwrap().code, code);
    assert!(c.recv_timeout(T).unwrap().is_none(), "closed after ERROR");
    match conn.recv_timeout(T).unwrap() {
        Incoming::Closed(CloseReason::Protocol(p)) => p,
        o => panic!("{o:?}"),
    }
}

#[test]
fn oversized_frame_after_auth_closes_with_structured_error() {
    let cfg = ChannelConfig {
        max_payload: 1000,
        ..Default::default()
    };
    let (l, port, token) = listener(cfg);
    let mut c = connect(port, &token);
    let conn = l.accept(T).unwrap();
    assert_eq!(c.welcome().max_payload, 1000);
    c.event(1, &[0; 1000]).unwrap(); // exactly the limit: fine
    let mut s = c.stream();
    s.write_all(&(16u32 + 1001).to_be_bytes()).unwrap();
    s.write_all(&[6, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2])
        .unwrap();
    match conn.recv().unwrap() {
        Incoming::Event(m) => assert_eq!(m.payload.len(), 1000),
        o => panic!("{o:?}"),
    }
    let p = expect_violation(&mut c, &conn, ErrorCode::FRAME_TOO_LARGE);
    assert!(matches!(
        p,
        ProtocolError::Frame(frame::FrameError::TooLarge {
            len: 1001,
            max: 1000
        })
    ));
}

#[test]
fn garbage_and_bad_sequence_after_auth_close_the_connection() {
    let (l, port, token) = listener(ChannelConfig::default());
    let mut c = connect(port, &token);
    let conn = l.accept(T).unwrap();
    c.stream()
        .write_all(&[
            0, 0, 0, 20, 0xee, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 2, 3, 4,
        ])
        .unwrap();
    assert!(matches!(
        expect_violation(&mut c, &conn, ErrorCode::PROTOCOL),
        ProtocolError::Frame(frame::FrameError::UnknownKind(0xee))
    ));

    let mut c = c.reconnect().unwrap();
    let conn = l.accept(T).unwrap();
    c.event(1, b"").unwrap();
    // Skip a sequence number.
    let mut f = Vec::new();
    frame::encode_frame(
        &mut f,
        &Header {
            kind: Kind::Event,
            flags: Flags::NONE,
            method: 1,
            id: 0,
            seq: 5,
        },
        b"",
    )
    .unwrap();
    c.stream().write_all(&f).unwrap();
    assert!(matches!(conn.recv().unwrap(), Incoming::Event(_)));
    assert_eq!(
        expect_violation(&mut c, &conn, ErrorCode::PROTOCOL),
        ProtocolError::Sequence {
            expected: 2,
            got: 5
        }
    );

    let mut c = c.reconnect().unwrap();
    let conn = l.accept(T).unwrap();
    c.respond(99, Flags::NONE, b"unsolicited").unwrap();
    assert_eq!(
        expect_violation(&mut c, &conn, ErrorCode::PROTOCOL),
        ProtocolError::Unexpected {
            kind: Kind::Response as u8,
            id: 99
        }
    );

    let mut c = c.reconnect().unwrap();
    let conn = l.accept(T).unwrap();
    c.send(Kind::Hello, Flags::NONE, 0, 0, b"").unwrap();
    assert!(matches!(
        expect_violation(&mut c, &conn, ErrorCode::PROTOCOL),
        ProtocolError::Unexpected { .. }
    ));
}

#[test]
fn peer_request_limit_is_enforced() {
    let cfg = ChannelConfig {
        max_peer_in_flight: 2,
        ..Default::default()
    };
    let (l, port, token) = listener(cfg);
    let mut c = connect(port, &token);
    assert_eq!(c.welcome().max_in_flight, 2);
    let conn = l.accept(T).unwrap();
    c.request(1, 1, b"").unwrap();
    c.request(2, 1, b"").unwrap();
    for _ in 0..2 {
        let Incoming::Request(m) = conn.recv().unwrap() else {
            panic!()
        };
        conn.respond(m.id, Flags::NONE, b"").unwrap();
    }
    c.request(3, 1, b"").unwrap();
    c.request(4, 1, b"").unwrap();
    c.request(5, 1, b"").unwrap();
    assert!(matches!(conn.recv().unwrap(), Incoming::Request(_)));
    assert!(matches!(conn.recv().unwrap(), Incoming::Request(_)));
    assert_eq!(
        conn.recv().unwrap(),
        Incoming::Closed(CloseReason::Protocol(ProtocolError::TooManyRequests))
    );
}

#[test]
fn drop_policy_discards_and_marks() {
    let cfg = ChannelConfig {
        overflow: Overflow::DropNewest,
        queue_items: 4,
        ..Default::default()
    };
    let (l, port, token) = listener(cfg);
    let mut c = connect(port, &token);
    let conn = l.accept(T).unwrap();
    for i in 0..10u8 {
        c.event(1, &[i]).unwrap();
    }
    c.event(1, b"x").unwrap(); // also dropped: the queue is still full
    c.request(1, 2, b"").unwrap();
    // Wait until the reader has processed everything: the reader handles frames in order, so
    // the BUSY answer to the request, sent last, is the last effect.
    let h = c.recv().unwrap().unwrap();
    assert_eq!((h.kind, h.id), (Kind::Error, 1));
    assert_eq!(
        RemoteError::decode(c.payload()).unwrap().code,
        ErrorCode::BUSY
    );
    let mut got = Vec::new();
    while let Some(item) = conn.try_recv().unwrap() {
        got.push(item);
    }
    assert_eq!(got.len(), 4);
    assert_eq!(conn.stats().dropped_by_host, 7);
    c.event(1, b"after").unwrap();
    assert_eq!(
        conn.recv().unwrap(),
        Incoming::Dropped {
            origin: Side::Host,
            method: 0,
            count: 7
        }
    );
    match conn.recv().unwrap() {
        Incoming::Event(m) => assert_eq!(m.payload, b"after"),
        o => panic!("{o:?}"),
    }
}

#[test]
fn block_policy_pushes_back_on_the_child() {
    let cfg = ChannelConfig {
        queue_items: 8,
        queue_bytes: 64 * 1024,
        ..Default::default()
    };
    let (l, port, token) = listener(cfg);
    let mut c = connect(port, &token);
    let conn = l.accept(T).unwrap();
    const N: u64 = 20_000;
    let writer = thread::spawn(move || {
        let payload = [0xabu8; 1000];
        for i in 0..N {
            let mut p = payload;
            p[..8].copy_from_slice(&i.to_be_bytes());
            c.event(1, &p).unwrap();
        }
        c
    });
    // Consumer stalls: the child must stop making progress (TCP pushes back) while the host's
    // queue stays within its bound.
    thread::sleep(Duration::from_millis(500));
    let s = conn.stats();
    assert!(s.blocked >= 1, "{s:?}");
    assert!(s.peak_queued_bytes <= 64 * 1024 + 2048, "{s:?}");
    assert!(
        !writer.is_finished(),
        "20 MB cannot fit in socket buffers plus a 64 KiB queue"
    );
    // Drain: everything arrives, in order, nothing lost.
    for i in 0..N {
        match conn.recv_timeout(T).unwrap() {
            Incoming::Event(m) => {
                assert_eq!(m.payload[..8], i.to_be_bytes());
                conn.recycle(m);
            }
            o => panic!("{o:?}"),
        }
    }
    writer.join().unwrap();
    let s = conn.stats();
    assert!(s.peak_queued_bytes <= 64 * 1024 + 2048, "{s:?}");
    assert_eq!(s.dropped_by_host, 0);
}

#[test]
fn listener_drop_stops_accepting_but_keeps_connections() {
    let (l, port, token) = listener(ChannelConfig::default());
    let mut c = connect(port, &token);
    let conn = l.accept(T).unwrap();
    drop(l);
    thread::sleep(Duration::from_millis(100));
    assert!(c.reconnect().is_err());
    conn.notify(1, b"still here").unwrap();
    assert_eq!(c.recv().unwrap().unwrap().kind, Kind::Event);
}

#[test]
fn busy_when_outgoing_queue_full() {
    let cfg = ChannelConfig {
        outgoing_frames: 2,
        ..Default::default()
    };
    let (l, port, token) = listener(cfg);
    let _c = connect(port, &token); // never reads
    let conn = l.accept(T).unwrap();
    let big = vec![0u8; 1 << 20];
    let deadline = Instant::now() + T;
    loop {
        match conn.notify(1, &big) {
            Ok(()) => assert!(Instant::now() < deadline, "never pushed back"),
            Err(ChannelError::Busy) => break,
            Err(e) => panic!("{e:?}"),
        }
    }
}

fn lane_cfg(items: usize) -> ChannelConfig {
    ChannelConfig {
        overflow: Overflow::DropNewest,
        queue_items: 4,
        priority: Some(PriorityLane {
            first: 0x0401,
            last: 0x0405,
            items,
            bytes: 1 << 20,
        }),
        ..Default::default()
    }
}

/// Fills the ordinary queue (4 items), then sends a request: its BUSY answer is the
/// reader's last effect (frames are handled in order), so after it everything sent before
/// has been routed.
fn sync(c: &mut TestClient, id: u32) {
    for _ in 0..5 {
        c.event(1, b"fill").unwrap();
    }
    c.request(id, 2, b"").unwrap();
    loop {
        let h = c.recv().unwrap().unwrap();
        if h.id == id {
            break;
        }
    }
}

#[test]
fn priority_lane_is_lossless_under_drop_newest_and_keeps_order() {
    let (l, port, token) = listener(lane_cfg(1024));
    let mut c = connect(port, &token);
    let conn = l.accept(T).unwrap();
    let lane = conn.take_priority_events().unwrap();
    assert!(conn.take_priority_events().is_none(), "taken once");
    for i in 0..200u16 {
        c.event(1, &i.to_be_bytes()).unwrap(); // ordinary: most are dropped
        c.event(0x0401 + i % 5, &i.to_be_bytes()).unwrap();
    }
    sync(&mut c, 1);
    for i in 0..200u16 {
        let m = lane.recv_timeout(T).unwrap();
        assert_eq!(
            (m.method, &m.payload[..]),
            (0x0401 + i % 5, &i.to_be_bytes()[..])
        );
    }
    assert_eq!(lane.try_recv().unwrap(), None);
    assert_eq!(lane.delivered(), 200);
    assert_eq!(lane.generation(), 1);
    // The ordinary queue kept its bound and counted its drops; no lane event leaked into it.
    let mut ordinary = 0;
    while let Some(item) = conn.try_recv().unwrap() {
        if let Incoming::Event(m) = item {
            assert_eq!(m.method, 1);
            ordinary += 1;
        }
    }
    assert_eq!(ordinary, 4);
    assert_eq!(conn.stats().dropped_by_host, 201);
}

#[test]
fn a_full_lane_pushes_back_on_the_child_and_loses_nothing() {
    let (l, port, token) = listener(lane_cfg(4));
    let mut c = connect(port, &token);
    let conn = l.accept(T).unwrap();
    let lane = conn.take_priority_events().unwrap();
    let sender = thread::spawn(move || {
        for i in 0..500u32 {
            c.event(0x0402, &i.to_be_bytes()).unwrap();
        }
        c
    });
    for i in 0..500u32 {
        if i % 50 == 0 {
            thread::sleep(Duration::from_millis(5)); // a slow consumer
        }
        let m = lane.recv_timeout(T).unwrap();
        assert_eq!(&m.payload[..], &i.to_be_bytes()[..]);
    }
    let _c = sender.join().unwrap();
    assert_eq!(conn.stats().dropped_by_host, 0);
}

#[test]
fn notify_runs_per_item_and_once_at_the_end() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (l, port, token) = listener(lane_cfg(1024));
    let mut c = connect(port, &token);
    let conn = l.accept(T).unwrap();
    let lane = conn.take_priority_events().unwrap();
    let n = Arc::new(AtomicUsize::new(0));
    let n2 = n.clone();
    assert!(lane.set_notify(move || {
        n2.fetch_add(1, Ordering::SeqCst);
    }));
    assert!(
        !lane.set_notify(|| {}),
        "only the first registration takes effect"
    );
    for i in 0..10u8 {
        c.event(0x0403, &[i]).unwrap();
    }
    sync(&mut c, 1);
    assert_eq!(n.load(Ordering::SeqCst), 10);
    drop(c);
    let deadline = Instant::now() + T;
    while n.load(Ordering::SeqCst) < 11 {
        assert!(Instant::now() < deadline, "no end notification");
        thread::sleep(Duration::from_millis(1));
    }
    for _ in 0..10 {
        lane.try_recv().unwrap().unwrap();
    }
    assert!(
        lane.try_recv().is_err(),
        "the lane ends with the connection"
    );
}

#[test]
fn a_dropped_lane_falls_back_to_the_incoming_queue() {
    let (l, port, token) = listener(lane_cfg(4));
    let mut c = connect(port, &token);
    let conn = l.accept(T).unwrap();
    drop(conn.take_priority_events().unwrap());
    c.event(0x0401, b"stop").unwrap();
    match conn.recv_timeout(T).unwrap() {
        Incoming::Event(m) => assert_eq!((m.method, &m.payload[..]), (0x0401, &b"stop"[..])),
        o => panic!("{o:?}"),
    }
}
