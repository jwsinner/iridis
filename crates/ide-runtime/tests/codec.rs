//! Framing property tests (split and merged reads at every byte boundary, oversized frames,
//! garbage, truncation) and allocation assertions for steady-state encode/decode (A-11a).

// HOT-OK: test code, not a hot path (proptest's assertion macros format).
#![allow(clippy::disallowed_macros)]

use std::io::{self, Read};

use ide_perf::alloc::CountingAlloc;
use ide_perf::assert_allocs;
use ide_runtime::channel::frame::{
    self, FRAME_OVERHEAD, FrameError, FrameReader, Header, Kind, ReadError,
};
use ide_runtime::channel::{Flags, Token};
use proptest::prelude::*;

#[global_allocator]
static ALLOC: CountingAlloc = CountingAlloc::system();

/// Reader that hands out `data` in chunks of the given sizes (cycled), like a socket that
/// delivers partial and merged segments.
struct Chunked<'a> {
    data: &'a [u8],
    pos: usize,
    chunks: &'a [usize],
    i: usize,
}

impl Read for Chunked<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = self.data.len() - self.pos;
        if left == 0 {
            return Ok(0);
        }
        let want = self.chunks[self.i % self.chunks.len()].max(1);
        self.i += 1;
        let n = want.min(left).min(buf.len());
        buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct F {
    header: Header,
    payload: Vec<u8>,
}

fn kind_strategy() -> impl Strategy<Value = Kind> {
    (1u8..=9).prop_map(|k| Kind::from_u8(k).unwrap())
}

fn frame_strategy(max_payload: usize) -> impl Strategy<Value = F> {
    (
        kind_strategy(),
        any::<bool>(),
        any::<u16>(),
        any::<u32>(),
        any::<u64>(),
        prop::collection::vec(any::<u8>(), 0..=max_payload),
    )
        .prop_map(|(kind, t, method, id, seq, payload)| F {
            header: Header {
                kind,
                flags: if t { Flags::TRUNCATED } else { Flags::NONE },
                method,
                id,
                seq,
            },
            payload,
        })
}

fn encode_all(frames: &[F]) -> Vec<u8> {
    let mut out = Vec::new();
    for f in frames {
        frame::encode_frame(&mut out, &f.header, &f.payload).unwrap();
    }
    out
}

/// Decodes everything; returns the frames and the terminating error, if any.
fn decode_all(src: &mut dyn Read, max: u32) -> (Vec<F>, Option<ReadError>) {
    let mut r = FrameReader::new(max);
    let mut payload = Vec::new();
    let mut out = Vec::new();
    loop {
        match r.read_frame(src, &mut payload) {
            Ok(Some(header)) => out.push(F {
                header,
                payload: payload.clone(),
            }),
            Ok(None) => return (out, None),
            Err(e) => return (out, Some(e)),
        }
    }
}

fn sample_frames() -> Vec<F> {
    let mk = |kind, method, id, seq, payload: &[u8]| F {
        header: Header {
            kind,
            flags: Flags::NONE,
            method,
            id,
            seq,
        },
        payload: payload.to_vec(),
    };
    vec![
        mk(Kind::Event, 1, 0, 1, b"suite.started"),
        mk(Kind::Event, 2, 0, 2, &[]),
        mk(Kind::Request, 9, 77, 3, &[0xff; 40]),
        mk(Kind::Response, 0, 77, 4, b"ok"),
        mk(Kind::Dropped, 2, 0, 5, &12u64.to_be_bytes()),
        mk(Kind::Detach, 0, 0, 6, &[0, 0]),
    ]
}

#[test]
fn split_at_every_byte_boundary() {
    let frames = sample_frames();
    let bytes = encode_all(&frames);
    for k in 0..=bytes.len() {
        let chunks = [k, bytes.len()];
        let mut src = Chunked {
            data: &bytes,
            pos: 0,
            chunks: &chunks,
            i: 0,
        };
        let (got, err) = decode_all(&mut src, 1024);
        assert!(err.is_none(), "split at {k}: {err:?}");
        assert_eq!(got, frames, "split at {k}");
    }
}

#[test]
fn one_byte_reads_and_one_merged_read() {
    let frames = sample_frames();
    let bytes = encode_all(&frames);
    for chunks in [[1usize], [bytes.len()]] {
        let mut src = Chunked {
            data: &bytes,
            pos: 0,
            chunks: &chunks,
            i: 0,
        };
        let (got, err) = decode_all(&mut src, 1024);
        assert!(err.is_none());
        assert_eq!(got, frames);
    }
}

#[test]
fn truncated_at_every_byte_is_reported() {
    let frames = sample_frames();
    let bytes = encode_all(&frames);
    let mut boundaries = vec![0];
    for f in &frames {
        boundaries.push(boundaries.last().unwrap() + FRAME_OVERHEAD + f.payload.len());
    }
    for cut in 0..bytes.len() {
        let mut src = &bytes[..cut];
        let (got, err) = decode_all(&mut src, 1024);
        let complete = boundaries.iter().filter(|&&b| b <= cut).count() - 1;
        assert_eq!(got, frames[..complete], "cut at {cut}");
        if boundaries.contains(&cut) {
            assert!(err.is_none(), "cut at boundary {cut}: {err:?}");
        } else {
            assert!(
                matches!(err, Some(ReadError::Frame(FrameError::Truncated { .. }))),
                "cut at {cut}: {err:?}"
            );
        }
    }
}

#[test]
fn oversized_frame_is_rejected_without_allocating() {
    let mut r = FrameReader::new(1024 * 1024);
    let mut payload = Vec::new();
    for declared in [u32::MAX, 16 + 1024 * 1024 + 1] {
        let mut bytes = declared.to_be_bytes().to_vec();
        bytes.extend_from_slice(&[6, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]);
        let mut src = &bytes[..];
        let err = assert_allocs!(0, || r.read_frame(&mut src, &mut payload)).unwrap_err();
        assert!(
            matches!(
                err,
                ReadError::Frame(FrameError::TooLarge { max: 1048576, len })
                    if len == u64::from(declared) - 16
            ),
            "{err:?}"
        );
        assert_eq!(payload.capacity(), 0);
        r = FrameReader::new(1024 * 1024);
    }
}

#[test]
fn bad_header_fields_are_rejected() {
    let cases: [(&[u8], FrameError); 3] = [
        (&[0, 0, 0, 15], FrameError::TooShort { len: 15 }),
        (&[0, 0, 0, 16, 0], FrameError::UnknownKind(0)),
        (&[0, 0, 0, 16, 6, 2], FrameError::ReservedFlags(2)),
    ];
    for (prefix, want) in cases {
        let mut bytes = prefix.to_vec();
        bytes.resize(FRAME_OVERHEAD, 0);
        let mut src = &bytes[..];
        let (got, err) = decode_all(&mut src, 64);
        assert!(got.is_empty());
        match err {
            Some(ReadError::Frame(e)) => assert_eq!(e, want),
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn steady_state_encode_and_decode_allocate_nothing() {
    let header = Header {
        kind: Kind::Event,
        flags: Flags::NONE,
        method: 3,
        id: 0,
        seq: 1,
    };
    let payload = [0x5au8; 200];
    let mut out = Vec::with_capacity(1024);
    let mut reader = FrameReader::new(1 << 20);
    let mut into = Vec::with_capacity(1024);
    // Warm up once, then the steady state must not allocate.
    frame::encode_frame(&mut out, &header, &payload).unwrap();
    for _ in 0..3 {
        out.clear();
        assert_allocs!(0, || frame::encode_frame(&mut out, &header, &payload)
            .unwrap());
        let mut src = &out[..];
        let h = assert_allocs!(0, || reader
            .read_frame(&mut src, &mut into)
            .unwrap()
            .unwrap());
        assert_eq!(h, header);
        assert_eq!(into, payload);
    }
    // Many frames per read: a 100-event batch, decoded from one buffer.
    out.clear();
    for seq in 0..100 {
        frame::encode_frame(&mut out, &Header { seq, ..header }, &payload).unwrap();
    }
    let mut src = &out[..];
    let n = assert_allocs!(0, || {
        let mut n = 0;
        while reader.read_frame(&mut src, &mut into).unwrap().is_some() {
            n += 1;
        }
        n
    });
    assert_eq!(n, 100);
}

#[test]
fn large_payload_decode_into_reused_buffer_allocates_nothing() {
    let big = vec![7u8; 1024 * 1024];
    let header = Header {
        kind: Kind::Response,
        flags: Flags::NONE,
        method: 0,
        id: 9,
        seq: 4,
    };
    let mut out = Vec::new();
    frame::encode_frame(&mut out, &header, &big).unwrap();
    let mut reader = FrameReader::new(2 << 20);
    let mut into = Vec::new();
    let mut src = &out[..];
    reader.read_frame(&mut src, &mut into).unwrap().unwrap(); // grows `into` once
    for chunks in [[out.len()], [1500], [65536]] {
        let mut src = Chunked {
            data: &out,
            pos: 0,
            chunks: &chunks,
            i: 0,
        };
        let h = assert_allocs!(0, || reader
            .read_frame(&mut src, &mut into)
            .unwrap()
            .unwrap());
        assert_eq!(h, header);
        assert!(into == big);
    }
}

#[test]
fn token_comparison_allocates_nothing() {
    let t = Token::generate().unwrap();
    let other = *Token::generate().unwrap().as_bytes();
    assert!(assert_allocs!(0, || t.ct_eq(t.as_bytes())));
    assert!(!assert_allocs!(0, || t.ct_eq(&other)));
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 256, ..ProptestConfig::default() })]

    #[test]
    fn random_frames_survive_random_chunking(
        frames in prop::collection::vec(frame_strategy(300), 0..20),
        chunks in prop::collection::vec(1usize..200, 1..10),
    ) {
        let bytes = encode_all(&frames);
        let mut src = Chunked { data: &bytes, pos: 0, chunks: &chunks, i: 0 };
        let (got, err) = decode_all(&mut src, 300);
        prop_assert!(err.is_none(), "{:?}", err);
        prop_assert_eq!(got, frames);
    }

    #[test]
    fn large_frames_survive_random_chunking(
        frames in prop::collection::vec(frame_strategy(100_000), 1..4),
        chunks in prop::collection::vec(1usize..70_000, 1..6),
    ) {
        let bytes = encode_all(&frames);
        let mut src = Chunked { data: &bytes, pos: 0, chunks: &chunks, i: 0 };
        let (got, err) = decode_all(&mut src, 100_000);
        prop_assert!(err.is_none(), "{:?}", err);
        prop_assert_eq!(got, frames);
    }

    #[test]
    fn garbage_never_panics_or_overallocates(
        bytes in prop::collection::vec(any::<u8>(), 0..4096),
        chunks in prop::collection::vec(1usize..64, 1..4),
    ) {
        let mut src = Chunked { data: &bytes, pos: 0, chunks: &chunks, i: 0 };
        let mut r = FrameReader::new(512);
        let mut payload = Vec::new();
        while let Ok(Some(_)) = r.read_frame(&mut src, &mut payload) {
            prop_assert!(payload.len() <= 512);
            // Capacity never exceeds what a valid frame within the limit needs (plus
            // `reserve`'s amortized growth).
            prop_assert!(payload.capacity() <= 1024);
        }
    }

    #[test]
    fn oversized_declared_lengths_are_always_rejected(
        len in (16u32 + 513)..=u32::MAX,
        rest in prop::collection::vec(any::<u8>(), 16..64),
    ) {
        let mut bytes = len.to_be_bytes().to_vec();
        bytes.extend_from_slice(&rest);
        let mut src = &bytes[..];
        let mut r = FrameReader::new(512);
        let mut payload = Vec::new();
        let e = r.read_frame(&mut src, &mut payload).unwrap_err();
        prop_assert!(matches!(e, ReadError::Frame(FrameError::TooLarge { .. })), "{:?}", e);
        prop_assert_eq!(payload.capacity(), 0);
    }
}
