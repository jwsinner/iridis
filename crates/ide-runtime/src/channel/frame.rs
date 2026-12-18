//! Frame layout, encoding and buffered decoding (wire format: `docs/protocol/framed-channel.md`).
//!
//! A frame on the wire is
//!
//! ```text
//! offset  size  field
//! 0       4     length   u32 big-endian: bytes that follow (header + payload), >= 16
//! 4       1     kind     Kind
//! 5       1     flags    Flags (unknown bits must be zero)
//! 6       2     method   u16 big-endian, application-defined (0 for control frames)
//! 8       4     id       u32 big-endian request ID (0 = none)
//! 12      8     seq      u64 big-endian per-direction sequence number
//! 20      ..    payload  length - 16 bytes, opaque to the channel
//! ```
//!
//! The 4-byte big-endian length prefix is exactly Erlang's `{packet, 4}` socket option, so the
//! Erlang helper and the ExUnit formatter get framing (and `{packet_size, N}` bounds) from the
//! VM. Everything is big-endian for the same reason (Erlang binary syntax default).
//!
//! Invariants upheld by [`FrameReader`]: a declared length is validated against the maximum
//! payload **before** any buffer is grown, so a hostile length never allocates; steady-state
//! decoding into a reused payload buffer allocates nothing; a stream that ends in the middle of
//! a frame is reported as [`FrameError::Truncated`], never as a short frame.

use std::fmt;
use std::io::{self, Read};

/// Bytes in the length prefix.
pub const PREFIX_LEN: usize = 4;
/// Bytes in the fixed header that follows the prefix (kind, flags, method, id, seq).
pub const HEADER_LEN: usize = 16;
/// Per-frame overhead on the wire: prefix plus header.
pub const FRAME_OVERHEAD: usize = PREFIX_LEN + HEADER_LEN;
/// Offset of the `seq` field from the start of an encoded frame (used to stamp sequence
/// numbers into already-encoded frames).
pub const SEQ_OFFSET: usize = 12;

/// Default maximum payload a receiver accepts: 2 MiB, twice spec §8.8.2's 1 MiB response
/// bound, so a child that bounds terms approximately is not cut off (ADR 0061).
pub const DEFAULT_MAX_PAYLOAD: u32 = 2 * 1024 * 1024;
/// Largest maximum payload any receiver may be configured with (64 MiB).
pub const MAX_PAYLOAD_LIMIT: u32 = 64 * 1024 * 1024;
/// Maximum payload accepted before authentication (the HELLO frame): unauthenticated peers
/// can never make the host buffer more than this.
pub const PRE_AUTH_MAX_PAYLOAD: u32 = 512;

/// Size of [`FrameReader`]'s read buffer. Small frames are parsed out of it (one `read`
/// syscall serves many frames); payloads larger than half of it are read directly into the
/// destination buffer.
pub const READ_BUF_LEN: usize = 64 * 1024;

/// Frame kind (header byte 4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Kind {
    /// Child → host, first frame: version range, capabilities, token.
    Hello = 1,
    /// Host → child, answer to HELLO: chosen version, session, generation, reconnect token.
    Welcome = 2,
    /// Either direction: a request; `id` ≠ 0, `method` names it.
    Request = 3,
    /// Answer to the request with the same `id`.
    Response = 4,
    /// Structured error; `id` names the failed request, or 0 for a connection-level error.
    Error = 5,
    /// Either direction: an unsolicited message; `id` = 0, `method` names it.
    Event = 6,
    /// Cancels the sender's request `id`; the receiver still answers it exactly once.
    Cancel = 7,
    /// Marker: the sender discarded `count` messages (payload: u64) of `method` (0 = mixed).
    Dropped = 8,
    /// Clean detach; payload: u16 reason. The receiver answers with DETACH and closes.
    Detach = 9,
}

impl Kind {
    /// Decodes a kind byte.
    #[inline]
    pub const fn from_u8(b: u8) -> Option<Kind> {
        Some(match b {
            1 => Kind::Hello,
            2 => Kind::Welcome,
            3 => Kind::Request,
            4 => Kind::Response,
            5 => Kind::Error,
            6 => Kind::Event,
            7 => Kind::Cancel,
            8 => Kind::Dropped,
            9 => Kind::Detach,
            _ => return None,
        })
    }
}

/// Frame flags (header byte 5). Unknown bits are a protocol error in version 1.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Flags(pub u8);

impl Flags {
    /// No flags.
    pub const NONE: Flags = Flags(0);
    /// The sender bounded this payload (spec §8.8.2): elements, depth or bytes were elided.
    /// Valid on REQUEST, RESPONSE and EVENT.
    pub const TRUNCATED: Flags = Flags(0x01);
    /// All bits defined in protocol version 1.
    pub const KNOWN: u8 = 0x01;

    /// Whether the TRUNCATED bit is set.
    #[inline]
    pub const fn truncated(self) -> bool {
        self.0 & Self::TRUNCATED.0 != 0
    }
}

/// Decoded fixed header of one frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    /// Frame kind.
    pub kind: Kind,
    /// Flags.
    pub flags: Flags,
    /// Application-defined method or event type (0 for control frames).
    pub method: u16,
    /// Request ID (0 = none).
    pub id: u32,
    /// Per-direction sequence number: 0 for HELLO/WELCOME, then +1 per frame.
    pub seq: u64,
}

impl Header {
    /// A header with no flags, method or ID.
    #[inline]
    pub const fn new(kind: Kind) -> Header {
        Header {
            kind,
            flags: Flags::NONE,
            method: 0,
            id: 0,
            seq: 0,
        }
    }

    /// Writes prefix and header for a payload of `payload_len` bytes into `out`.
    ///
    /// The caller guarantees `payload_len <= u32::MAX - HEADER_LEN` (checked by
    /// [`encode_frame`]).
    #[inline]
    pub fn write_prefix(&self, payload_len: usize, out: &mut [u8; FRAME_OVERHEAD]) {
        let len = (HEADER_LEN + payload_len) as u32;
        out[0..4].copy_from_slice(&len.to_be_bytes());
        out[4] = self.kind as u8;
        out[5] = self.flags.0;
        out[6..8].copy_from_slice(&self.method.to_be_bytes());
        out[8..12].copy_from_slice(&self.id.to_be_bytes());
        out[12..20].copy_from_slice(&self.seq.to_be_bytes());
    }
}

/// A frame that is malformed or violates a limit. Every variant closes the connection; the
/// host first sends an ERROR frame with [`FrameError::code`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameError {
    /// The declared payload exceeds the receiver's maximum. Nothing was allocated for it.
    TooLarge {
        /// Declared payload length.
        len: u64,
        /// Receiver's maximum payload.
        max: u32,
    },
    /// The length field is smaller than the 16-byte header.
    TooShort {
        /// Declared length (header + payload).
        len: u32,
    },
    /// Unknown kind byte.
    UnknownKind(u8),
    /// Flag bits not defined in this protocol version.
    ReservedFlags(u8),
    /// The stream ended inside a frame.
    Truncated {
        /// Bytes of the frame (prefix included) that arrived.
        got: u64,
        /// Bytes the frame needed.
        needed: u64,
    },
}

impl FrameError {
    /// Wire error code sent to the peer before closing.
    pub const fn code(&self) -> super::ErrorCode {
        match self {
            FrameError::TooLarge { .. } => super::ErrorCode::FRAME_TOO_LARGE,
            _ => super::ErrorCode::PROTOCOL,
        }
    }
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            FrameError::TooLarge { len, max } => {
                write!(
                    f,
                    "frame payload of {len} bytes exceeds the maximum of {max}"
                )
            }
            FrameError::TooShort { len } => {
                write!(
                    f,
                    "frame length {len} is shorter than the {HEADER_LEN}-byte header"
                )
            }
            FrameError::UnknownKind(k) => write!(f, "unknown frame kind {k}"),
            FrameError::ReservedFlags(b) => write!(f, "reserved frame flag bits set: {b:#04x}"),
            FrameError::Truncated { got, needed } => {
                write!(f, "stream ended inside a frame ({got} of {needed} bytes)")
            }
        }
    }
}

impl std::error::Error for FrameError {}

/// Parses and validates prefix and header. Returns the header and the payload length.
///
/// Pure and allocation-free; checks the length against `max_payload` before anything else
/// looks at it.
#[inline]
pub fn decode_prefix(
    bytes: &[u8; FRAME_OVERHEAD],
    max_payload: u32,
) -> Result<(Header, u32), FrameError> {
    let len = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    if len < HEADER_LEN as u32 {
        return Err(FrameError::TooShort { len });
    }
    let payload_len = len - HEADER_LEN as u32;
    if payload_len > max_payload {
        return Err(FrameError::TooLarge {
            len: u64::from(payload_len),
            max: max_payload,
        });
    }
    let kind = Kind::from_u8(bytes[4]).ok_or(FrameError::UnknownKind(bytes[4]))?;
    let flags = bytes[5];
    if flags & !Flags::KNOWN != 0 {
        return Err(FrameError::ReservedFlags(flags));
    }
    let method = u16::from_be_bytes([bytes[6], bytes[7]]);
    let id = u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    let mut seq = [0u8; 8];
    seq.copy_from_slice(&bytes[12..20]);
    Ok((
        Header {
            kind,
            flags: Flags(flags),
            method,
            id,
            seq: u64::from_be_bytes(seq),
        },
        payload_len,
    ))
}

/// Appends one encoded frame to `out`. Allocates only if `out` lacks capacity, so encoding
/// into a reused buffer is allocation-free in steady state.
#[inline]
pub fn encode_frame(out: &mut Vec<u8>, header: &Header, payload: &[u8]) -> Result<(), FrameError> {
    if payload.len() > MAX_PAYLOAD_LIMIT as usize {
        return Err(FrameError::TooLarge {
            len: payload.len() as u64,
            max: MAX_PAYLOAD_LIMIT,
        });
    }
    let mut prefix = [0u8; FRAME_OVERHEAD];
    header.write_prefix(payload.len(), &mut prefix);
    out.reserve(FRAME_OVERHEAD + payload.len());
    out.extend_from_slice(&prefix);
    out.extend_from_slice(payload);
    Ok(())
}

/// Error from [`FrameReader::read_frame`].
#[derive(Debug)]
pub enum ReadError {
    /// Malformed frame or limit violation.
    Frame(FrameError),
    /// The underlying reader failed (including read timeouts).
    Io(io::Error),
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReadError::Frame(e) => e.fmt(f),
            ReadError::Io(e) => write!(f, "read failed: {e}"),
        }
    }
}

impl std::error::Error for ReadError {}

impl From<FrameError> for ReadError {
    fn from(e: FrameError) -> Self {
        ReadError::Frame(e)
    }
}

/// Buffered frame decoder over any [`Read`].
///
/// One `read` call fills up to [`READ_BUF_LEN`] bytes, from which small frames are parsed
/// without further syscalls; large payloads bypass the buffer. The reader keeps no
/// per-frame state between calls except bytes already buffered, so it can be handed from the
/// authenticating thread to the connection's reader thread.
pub struct FrameReader {
    buf: Box<[u8]>,
    start: usize,
    end: usize,
    max_payload: u32,
}

impl fmt::Debug for FrameReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FrameReader")
            .field("buffered", &(self.end - self.start))
            .field("max_payload", &self.max_payload)
            .finish()
    }
}

impl FrameReader {
    /// A reader accepting payloads up to `max_payload` bytes (clamped to
    /// [`MAX_PAYLOAD_LIMIT`]). Allocates its 64 KiB buffer once.
    pub fn new(max_payload: u32) -> FrameReader {
        FrameReader {
            buf: vec![0u8; READ_BUF_LEN].into_boxed_slice(),
            start: 0,
            end: 0,
            max_payload: max_payload.min(MAX_PAYLOAD_LIMIT),
        }
    }

    /// Changes the maximum payload (e.g. from the pre-authentication limit to the session's).
    pub fn set_max_payload(&mut self, max_payload: u32) {
        self.max_payload = max_payload.min(MAX_PAYLOAD_LIMIT);
    }

    /// Current maximum payload.
    pub fn max_payload(&self) -> u32 {
        self.max_payload
    }

    /// Whether a complete frame is buffered, i.e. the next [`read_frame`](Self::read_frame)
    /// returns without reading from the source (or fails without reading).
    pub fn has_frame(&self) -> bool {
        let b = &self.buf[self.start..self.end];
        if b.len() < PREFIX_LEN {
            return false;
        }
        let len = u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize;
        // Invalid lengths fail without reading, so they count as "complete".
        b.len() >= PREFIX_LEN + len
            || len < HEADER_LEN
            || len - HEADER_LEN > self.max_payload as usize
    }

    /// Bytes read from the source but not yet returned as frames.
    pub fn buffered(&self) -> usize {
        self.end - self.start
    }

    /// Reads one frame. Its payload replaces the contents of `payload` (capacity is reused).
    ///
    /// Returns `Ok(None)` on end of stream at a frame boundary. On error the reader's state
    /// is unspecified and the stream must be closed.
    pub fn read_frame<R: Read + ?Sized>(
        &mut self,
        src: &mut R,
        payload: &mut Vec<u8>,
    ) -> Result<Option<Header>, ReadError> {
        // Prefix + header.
        while self.buffered() < FRAME_OVERHEAD {
            if self.start > 0 && self.buf.len() - self.start < FRAME_OVERHEAD {
                self.compact();
            }
            if self.fill(src)? == 0 {
                let got = self.buffered();
                if got == 0 {
                    return Ok(None);
                }
                return Err(ReadError::Frame(FrameError::Truncated {
                    got: got as u64,
                    needed: FRAME_OVERHEAD as u64,
                }));
            }
        }
        let mut pre = [0u8; FRAME_OVERHEAD];
        pre.copy_from_slice(&self.buf[self.start..self.start + FRAME_OVERHEAD]);
        let (header, plen) = decode_prefix(&pre, self.max_payload)?;
        self.start += FRAME_OVERHEAD;
        let plen = plen as usize;

        payload.clear();
        // Validated above: `plen <= max_payload`, so this never reserves a hostile size.
        payload.reserve(plen);
        let take = plen.min(self.buffered());
        payload.extend_from_slice(&self.buf[self.start..self.start + take]);
        self.start += take;
        if self.start == self.end {
            self.start = 0;
            self.end = 0;
        }
        let mut missing = plen - take;
        if missing == 0 {
            return Ok(Some(header));
        }
        let truncated = |have: usize| {
            ReadError::Frame(FrameError::Truncated {
                got: (FRAME_OVERHEAD + have) as u64,
                needed: (FRAME_OVERHEAD + plen) as u64,
            })
        };
        if missing >= READ_BUF_LEN / 2 {
            // Large payload: read straight into the destination (capacity already reserved,
            // so `read_to_end` stays within it and does not allocate).
            let got = read_exact_into(src, payload, missing)?;
            if got < missing {
                return Err(truncated(payload.len()));
            }
            return Ok(Some(header));
        }
        while missing > 0 {
            // Buffer is empty here (everything buffered was consumed above).
            if self.fill(src)? == 0 {
                return Err(truncated(payload.len()));
            }
            let take = missing.min(self.buffered());
            payload.extend_from_slice(&self.buf[self.start..self.start + take]);
            self.start += take;
            missing -= take;
        }
        if self.start == self.end {
            self.start = 0;
            self.end = 0;
        }
        Ok(Some(header))
    }

    fn compact(&mut self) {
        self.buf.copy_within(self.start..self.end, 0);
        self.end -= self.start;
        self.start = 0;
    }

    /// One `read` into the free tail of the buffer; retries on `Interrupted`.
    fn fill<R: Read + ?Sized>(&mut self, src: &mut R) -> Result<usize, ReadError> {
        if self.start == self.end {
            self.start = 0;
            self.end = 0;
        }
        loop {
            match src.read(&mut self.buf[self.end..]) {
                Ok(n) => {
                    self.end += n;
                    return Ok(n);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(ReadError::Io(e)),
            }
        }
    }
}

/// Appends up to `n` bytes from `src` to `dst` (whose spare capacity is at least `n`);
/// returns how many arrived before end of stream.
fn read_exact_into<R: Read + ?Sized>(
    src: &mut R,
    dst: &mut Vec<u8>,
    n: usize,
) -> Result<usize, ReadError> {
    let before = dst.len();
    let mut limited = src.take(n as u64);
    loop {
        match limited.read_to_end(dst) {
            Ok(_) => return Ok(dst.len() - before),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(ReadError::Io(e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_header() {
        let h = Header {
            kind: Kind::Event,
            flags: Flags::TRUNCATED,
            method: 0x0102,
            id: 0x0304_0506,
            seq: 0x0708_090a_0b0c_0d0e,
        };
        let mut out = Vec::new();
        encode_frame(&mut out, &h, b"abc").unwrap();
        assert_eq!(
            out,
            [
                0, 0, 0, 19, 6, 1, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, b'a', b'b', b'c'
            ]
        );
        let mut pre = [0u8; FRAME_OVERHEAD];
        pre.copy_from_slice(&out[..FRAME_OVERHEAD]);
        assert_eq!(decode_prefix(&pre, 3).unwrap(), (h, 3));
        assert_eq!(
            decode_prefix(&pre, 2),
            Err(FrameError::TooLarge { len: 3, max: 2 })
        );
    }

    #[test]
    fn rejects_bad_headers() {
        let mut pre = [0u8; FRAME_OVERHEAD];
        pre[3] = 15;
        assert_eq!(
            decode_prefix(&pre, 100),
            Err(FrameError::TooShort { len: 15 })
        );
        pre[3] = 16;
        pre[4] = 0;
        assert_eq!(decode_prefix(&pre, 100), Err(FrameError::UnknownKind(0)));
        pre[4] = 6;
        pre[5] = 0x80;
        assert_eq!(
            decode_prefix(&pre, 100),
            Err(FrameError::ReservedFlags(0x80))
        );
    }
}
