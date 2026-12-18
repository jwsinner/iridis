//! Instruction counts for frame encode/decode (Callgrind via gungraun; run with
//! `cargo xtask bench instr --package ide-runtime`). Buffers and the reader are created in
//! setup, so the measured bodies are the steady state: reused buffers, no allocation (also
//! asserted in `tests/codec.rs`). Floors and ratios: `docs/perf/a-11a-channel.md`.

// gungraun's macros generate undocumented public items and call `format!`.
#![allow(missing_docs)]
#![allow(clippy::disallowed_macros)] // HOT-OK: benchmark harness only

use std::hint::black_box;

use gungraun::{library_benchmark, library_benchmark_group, main};
use ide_runtime::channel::frame::{self, FrameReader, Header, Kind};
use ide_runtime::channel::{Flags, Token};

const EVENT: Header = Header {
    kind: Kind::Event,
    flags: Flags::NONE,
    method: 3,
    id: 0,
    seq: 1,
};

struct EncodeInput {
    out: Vec<u8>,
    payload: Vec<u8>,
}

fn encode_setup(payload_len: usize, frames: usize) -> EncodeInput {
    let mut out = Vec::with_capacity(frames * (frame::FRAME_OVERHEAD + payload_len));
    let payload = vec![0x5a; payload_len];
    // Touch the output once so page faults are not measured.
    out.resize(out.capacity(), 0);
    out.clear();
    EncodeInput { out, payload }
}

fn enc_200() -> EncodeInput {
    encode_setup(200, 1)
}

fn enc_200x100() -> EncodeInput {
    encode_setup(200, 100)
}

fn enc_1mib() -> EncodeInput {
    encode_setup(1 << 20, 1)
}

#[library_benchmark]
#[bench::event_200b(setup = enc_200)]
#[bench::response_1mib(setup = enc_1mib)]
fn encode_one(mut input: EncodeInput) -> usize {
    frame::encode_frame(&mut input.out, black_box(&EVENT), black_box(&input.payload)).unwrap();
    black_box(input.out.len())
}

#[library_benchmark]
#[bench::events_100x200b(setup = enc_200x100)]
fn encode_batch(mut input: EncodeInput) -> usize {
    for seq in 0..100u64 {
        let h = Header { seq, ..EVENT };
        frame::encode_frame(&mut input.out, black_box(&h), black_box(&input.payload)).unwrap();
    }
    black_box(input.out.len())
}

struct DecodeInput {
    bytes: Vec<u8>,
    reader: FrameReader,
    payload: Vec<u8>,
}

fn decode_setup(payload_len: usize, frames: usize) -> DecodeInput {
    let mut bytes = Vec::new();
    let p = vec![0x5a; payload_len];
    for seq in 0..frames as u64 {
        frame::encode_frame(&mut bytes, &Header { seq, ..EVENT }, &p).unwrap();
    }
    let mut reader = FrameReader::new(2 << 20);
    let mut payload = Vec::with_capacity(payload_len);
    // Warm the reader's buffer and the payload buffer.
    let mut src = &bytes[..];
    while reader.read_frame(&mut src, &mut payload).unwrap().is_some() {}
    DecodeInput {
        bytes,
        reader,
        payload,
    }
}

fn dec_200() -> DecodeInput {
    decode_setup(200, 1)
}

fn dec_200x100() -> DecodeInput {
    decode_setup(200, 100)
}

fn dec_1mib() -> DecodeInput {
    decode_setup(1 << 20, 1)
}

#[library_benchmark]
#[bench::event_200b(setup = dec_200)]
#[bench::response_1mib(setup = dec_1mib)]
fn decode_one(mut input: DecodeInput) -> u64 {
    let mut src = black_box(&input.bytes[..]);
    let h = input
        .reader
        .read_frame(&mut src, &mut input.payload)
        .unwrap()
        .unwrap();
    black_box(h.seq + input.payload.len() as u64)
}

#[library_benchmark]
#[bench::events_100x200b(setup = dec_200x100)]
fn decode_batch(mut input: DecodeInput) -> u64 {
    let mut src = black_box(&input.bytes[..]);
    let mut acc = 0;
    while let Some(h) = input
        .reader
        .read_frame(&mut src, &mut input.payload)
        .unwrap()
    {
        acc += h.seq + input.payload.len() as u64;
    }
    black_box(acc)
}

fn tokens() -> (Token, [u8; 64]) {
    let t = Token::generate().unwrap();
    let same = *t.as_bytes();
    (t, same)
}

#[library_benchmark]
#[bench::match_64(setup = tokens)]
fn token_ct_eq((token, other): (Token, [u8; 64])) -> bool {
    black_box(token.ct_eq(black_box(&other)))
}

library_benchmark_group!(name = encode, benchmarks = [encode_one, encode_batch]);
library_benchmark_group!(name = decode, benchmarks = [decode_one, decode_batch]);
library_benchmark_group!(name = auth, benchmarks = [token_ct_eq]);
main!(library_benchmark_groups = encode, decode, auth);
