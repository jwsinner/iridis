//! Byte-exact wire examples from `docs/protocol/framed-channel.md` (fixture tests: the
//! Erlang helper and the ExUnit formatter test against the same bytes).

// HOT-OK: test code, not a hot path.
#![allow(clippy::disallowed_macros)]

use ide_runtime::channel::frame::{self, Header};
use ide_runtime::channel::{Encoding, ErrorCode, Flags, Hello, Kind, RemoteError, Token, Welcome};

fn hex(bytes: &[u8]) -> String {
    const H: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 3);
    for (i, b) in bytes.iter().enumerate() {
        if i > 0 {
            s.push(' ');
        }
        s.push(H[(b >> 4) as usize] as char);
        s.push(H[(b & 15) as usize] as char);
    }
    s
}

fn frame(kind: Kind, flags: Flags, method: u16, id: u32, seq: u64, payload: &[u8]) -> String {
    let mut out = Vec::new();
    frame::encode_frame(
        &mut out,
        &Header {
            kind,
            flags,
            method,
            id,
            seq,
        },
        payload,
    )
    .unwrap();
    hex(&out)
}

fn main_examples() -> Vec<(&'static str, String)> {
    let token = Token::from_hex(&"00112233445566778899aabbccddeeff".repeat(2)).unwrap();
    let reconnect = Token::from_hex(&"ffeeddccbbaa99887766554433221100".repeat(2)).unwrap();
    let mut hello = Vec::new();
    Hello {
        min_version: 1,
        max_version: 1,
        protocol: 2,
        protocol_version: 1,
        capabilities: 0x3,
        max_payload: 1 << 20,
        encoding: Encoding::ETF,
        token: *token.as_bytes(),
        agent: "iridis_helper/0.1".into(),
    }
    .encode(&mut hello);
    let mut welcome = Vec::new();
    Welcome {
        version: 1,
        protocol_version: 1,
        max_payload: 2 << 20,
        capabilities: 0x1,
        session_id: 0x0123_4567_89ab_cdef,
        generation: 1,
        max_in_flight: 16,
        reconnect_token: reconnect,
    }
    .encode(&mut welcome);
    let mut error = Vec::new();
    RemoteError::encode(ErrorCode::CANCELLED, "cancelled", &[], &mut error);
    vec![
        ("hello", frame(Kind::Hello, Flags::NONE, 0, 0, 0, &hello)),
        (
            "welcome",
            frame(Kind::Welcome, Flags::NONE, 0, 0, 0, &welcome),
        ),
        (
            "event",
            frame(
                Kind::Event,
                Flags::NONE,
                0x0010,
                0,
                1,
                &[0x83, 0x77, 0x02, b'o', b'k'],
            ),
        ),
        (
            "request",
            frame(
                Kind::Request,
                Flags::NONE,
                0x0101,
                1,
                1,
                br#"{"limit":500}"#,
            ),
        ),
        (
            "request2",
            frame(Kind::Request, Flags::NONE, 0x0102, 2, 2, b"{}"),
        ),
        ("cancel", frame(Kind::Cancel, Flags::NONE, 0, 2, 3, &[])),
        (
            "response",
            frame(Kind::Response, Flags::TRUNCATED, 0, 1, 2, b"[]"),
        ),
        ("error", frame(Kind::Error, Flags::NONE, 0, 2, 3, &error)),
        (
            "dropped",
            frame(
                Kind::Dropped,
                Flags::NONE,
                0x0010,
                0,
                4,
                &12u64.to_be_bytes(),
            ),
        ),
        (
            "detach",
            frame(Kind::Detach, Flags::NONE, 0, 0, 5, &0u16.to_be_bytes()),
        ),
    ]
}

/// Expected bytes, identical to the examples in docs/protocol/framed-channel.md §7.
const EXPECTED: &[(&str, &str)] = &[
    (
        "hello",
        concat!(
            "00 00 00 7d 01 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 49 52 43 48 ",
            "00 01 00 01 00 02 00 01 00 00 00 00 00 00 00 03 00 10 00 00 01 00 00 00 ",
            "30 30 31 31 32 32 33 33 34 34 35 35 36 36 37 37 38 38 39 39 61 61 62 62 ",
            "63 63 64 64 65 65 66 66 30 30 31 31 32 32 33 33 34 34 35 35 36 36 37 37 ",
            "38 38 39 39 61 61 62 62 63 63 64 64 65 65 66 66 69 72 69 64 69 73 5f 68 ",
            "65 6c 70 65 72 2f 30 2e 31",
        ),
    ),
    (
        "welcome",
        concat!(
            "00 00 00 70 02 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 01 00 01 ",
            "00 20 00 00 00 00 00 00 00 00 00 01 01 23 45 67 89 ab cd ef 00 00 00 01 ",
            "00 00 00 10 66 66 65 65 64 64 63 63 62 62 61 61 39 39 38 38 37 37 36 36 ",
            "35 35 34 34 33 33 32 32 31 31 30 30 66 66 65 65 64 64 63 63 62 62 61 61 ",
            "39 39 38 38 37 37 36 36 35 35 34 34 33 33 32 32 31 31 30 30",
        ),
    ),
    (
        "event",
        concat!(
            "00 00 00 15 06 00 00 10 00 00 00 00 00 00 00 00 00 00 00 01 83 77 02 6f ",
            "6b",
        ),
    ),
    (
        "request",
        concat!(
            "00 00 00 1d 03 00 01 01 00 00 00 01 00 00 00 00 00 00 00 01 7b 22 6c 69 ",
            "6d 69 74 22 3a 35 30 30 7d",
        ),
    ),
    (
        "request2",
        "00 00 00 12 03 00 01 02 00 00 00 02 00 00 00 00 00 00 00 02 7b 7d",
    ),
    (
        "cancel",
        "00 00 00 10 07 00 00 00 00 00 00 02 00 00 00 00 00 00 00 03",
    ),
    (
        "response",
        "00 00 00 12 04 01 00 00 00 00 00 01 00 00 00 00 00 00 00 02 5b 5d",
    ),
    (
        "error",
        concat!(
            "00 00 00 1d 05 00 00 00 00 00 00 02 00 00 00 00 00 00 00 03 00 06 00 09 ",
            "63 61 6e 63 65 6c 6c 65 64",
        ),
    ),
    (
        "dropped",
        concat!(
            "00 00 00 18 08 00 00 10 00 00 00 00 00 00 00 00 00 00 00 04 00 00 00 00 ",
            "00 00 00 0c",
        ),
    ),
    (
        "detach",
        "00 00 00 12 09 00 00 00 00 00 00 00 00 00 00 00 00 00 00 05 00 00",
    ),
];

#[test]
fn encoder_matches_the_documented_bytes() {
    let got = main_examples();
    assert_eq!(got.len(), EXPECTED.len());
    for ((name, hex), (want_name, want)) in got.iter().zip(EXPECTED) {
        assert_eq!(name, want_name);
        assert_eq!(hex, want, "{name}");
    }
}

#[test]
fn documented_bytes_decode() {
    for (name, h) in EXPECTED {
        let bytes: Vec<u8> = h
            .split(' ')
            .map(|b| u8::from_str_radix(b, 16).unwrap())
            .collect();
        let mut src = &bytes[..];
        let mut r = frame::FrameReader::new(1 << 20);
        let mut payload = Vec::new();
        let header = r.read_frame(&mut src, &mut payload).unwrap().unwrap();
        assert!(
            r.read_frame(&mut src, &mut payload).unwrap().is_none(),
            "{name}"
        );
        match *name {
            "hello" => {
                let hello = Hello::decode(&payload).unwrap();
                assert_eq!(
                    (header.kind, hello.agent.as_str()),
                    (Kind::Hello, "iridis_helper/0.1")
                );
            }
            "welcome" => {
                let w = Welcome::decode(&payload).unwrap();
                assert_eq!((w.session_id, w.generation), (0x0123_4567_89ab_cdef, 1));
            }
            "error" => {
                let e = RemoteError::decode(&payload).unwrap();
                assert_eq!(
                    (e.code, e.message.as_str()),
                    (ErrorCode::CANCELLED, "cancelled")
                );
            }
            _ => {}
        }
    }
}
