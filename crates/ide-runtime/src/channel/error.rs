//! Structured errors: wire error codes, ERROR frame payloads, local errors and close reasons.

use std::fmt;
use std::io;

use super::frame::FrameError;
use super::handshake::HandshakeError;

/// Wire error code carried in ERROR frames (u16). Codes below `0x8000` are defined by the
/// channel; `0x8000..=0xFFFF` belong to the application protocol (A-11, A-12).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ErrorCode(pub u16);

impl ErrorCode {
    /// Malformed frame, unexpected kind, bad sequence number or other protocol violation.
    pub const PROTOCOL: ErrorCode = ErrorCode(1);
    /// A frame exceeded the receiver's maximum payload.
    pub const FRAME_TOO_LARGE: ErrorCode = ErrorCode(2);
    /// No channel version in common.
    pub const UNSUPPORTED_VERSION: ErrorCode = ErrorCode(3);
    /// Application protocol, protocol version or encoding not accepted by the host.
    pub const UNSUPPORTED_PROTOCOL: ErrorCode = ErrorCode(4);
    /// The request's method is unknown to the receiver.
    pub const UNKNOWN_METHOD: ErrorCode = ErrorCode(5);
    /// The request was cancelled before it completed.
    pub const CANCELLED: ErrorCode = ErrorCode(6);
    /// The receiver gave up on the request (its own timeout, e.g. the 2 s state call).
    pub const TIMEOUT: ErrorCode = ErrorCode(7);
    /// Too many requests in flight, or the receiver's queue is full.
    pub const BUSY: ErrorCode = ErrorCode(8);
    /// The request failed; message and detail say why.
    pub const FAILED: ErrorCode = ErrorCode(9);
    /// The response would exceed the receiver's maximum payload even after bounding.
    pub const RESPONSE_TOO_LARGE: ErrorCode = ErrorCode(10);
    /// First application-defined code.
    pub const APPLICATION_BASE: u16 = 0x8000;
}

/// An ERROR frame's payload, decoded: `code u16 | message_len u16 | message | detail`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteError {
    /// Error code.
    pub code: ErrorCode,
    /// Human-readable UTF-8 message (lossily decoded).
    pub message: String,
    /// Application-encoded detail (the session's encoding); may be empty.
    pub detail: Vec<u8>,
}

impl RemoteError {
    /// Appends an encoded ERROR payload to `out`. Messages longer than 65,535 bytes are cut
    /// at a character boundary.
    pub fn encode(code: ErrorCode, message: &str, detail: &[u8], out: &mut Vec<u8>) {
        let mut end = message.len().min(u16::MAX as usize);
        while !message.is_char_boundary(end) {
            end -= 1;
        }
        out.extend_from_slice(&code.0.to_be_bytes());
        out.extend_from_slice(&(end as u16).to_be_bytes());
        out.extend_from_slice(&message.as_bytes()[..end]);
        out.extend_from_slice(detail);
    }

    /// Decodes an ERROR payload; `None` if it is shorter than its declared message.
    pub fn decode(payload: &[u8]) -> Option<RemoteError> {
        if payload.len() < 4 {
            return None;
        }
        let code = u16::from_be_bytes([payload[0], payload[1]]);
        let mlen = u16::from_be_bytes([payload[2], payload[3]]) as usize;
        let msg = payload.get(4..4 + mlen)?;
        Some(RemoteError {
            code: ErrorCode(code),
            message: String::from_utf8_lossy(msg).into_owned(),
            detail: payload[4 + mlen..].to_vec(),
        })
    }
}

impl fmt::Display for RemoteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "peer error {}: {}", self.code.0, self.message)
    }
}

/// Which side ended a connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// The IDE.
    Host,
    /// The child (helper or formatter).
    Peer,
}

/// Why a connection ended. Delivered once, as the last [`Incoming`](super::Incoming) item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CloseReason {
    /// A DETACH frame was exchanged (clean detach).
    Detached {
        /// Who sent the first DETACH.
        by: Side,
        /// Reason code from the DETACH payload (0 = normal).
        reason: u16,
    },
    /// The peer closed the socket without DETACH (e.g. the VM crashed or was killed),
    /// including a connection reset or aborted by the peer's OS (the raw error kind is in
    /// [`ConnectionStats::peer_close_error`](super::ConnectionStats::peer_close_error)).
    PeerClosed,
    /// The child reconnected; this connection's generation is stale.
    Superseded {
        /// Generation of the connection that replaced this one.
        by_generation: u32,
    },
    /// The peer violated the protocol; an ERROR frame was sent before closing.
    Protocol(ProtocolError),
    /// The peer sent an ERROR frame with no request ID (connection-level error).
    PeerError(RemoteError),
    /// Socket error.
    Io(io::ErrorKind),
    /// The host dropped the connection without detaching.
    Local,
}

/// A protocol violation by the peer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProtocolError {
    /// Malformed frame or limit violation.
    Frame(FrameError),
    /// A frame's `seq` was not the previous one plus one.
    Sequence {
        /// Expected sequence number.
        expected: u64,
        /// Received sequence number.
        got: u64,
    },
    /// A frame kind not allowed after the handshake, or with invalid fields (e.g. a REQUEST
    /// with ID 0, a RESPONSE for an unknown ID).
    Unexpected {
        /// Kind byte.
        kind: u8,
        /// Request ID field.
        id: u32,
    },
    /// The peer exceeded the advertised number of requests in flight.
    TooManyRequests,
    /// A control frame's payload had the wrong length.
    BadPayload {
        /// Kind byte.
        kind: u8,
    },
}

impl ProtocolError {
    /// Wire code sent to the peer before closing.
    pub const fn code(&self) -> ErrorCode {
        match self {
            ProtocolError::Frame(e) => e.code(),
            _ => ErrorCode::PROTOCOL,
        }
    }
}

impl fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProtocolError::Frame(e) => e.fmt(f),
            ProtocolError::Sequence { expected, got } => {
                write!(f, "sequence number {got}, expected {expected}")
            }
            ProtocolError::Unexpected { kind, id } => {
                write!(f, "unexpected frame kind {kind} with id {id}")
            }
            ProtocolError::TooManyRequests => f.write_str("too many requests in flight"),
            ProtocolError::BadPayload { kind } => {
                write!(f, "bad payload length for frame kind {kind}")
            }
        }
    }
}

/// Errors returned by channel operations.
#[derive(Debug)]
pub enum ChannelError {
    /// The operation's deadline passed.
    Timeout,
    /// A bounded queue is full or the request limit is reached; retry later (backpressure).
    Busy,
    /// The handle belongs to an older connection generation (the child reconnected).
    Stale {
        /// The handle's generation.
        generation: u32,
        /// The session's current generation.
        current: u32,
    },
    /// The connection has ended; [`CloseReason`] says why.
    Closed(CloseReason),
    /// The payload exceeds the peer's advertised maximum.
    TooLarge {
        /// Payload length.
        len: usize,
        /// Peer's maximum payload.
        max: u32,
    },
    /// The peer answered the request with an ERROR frame.
    Remote(RemoteError),
    /// The handshake failed (client side, or a listener that stopped).
    Handshake(HandshakeError),
    /// A frame could not be read.
    Frame(FrameError),
    /// Socket or OS error.
    Io(io::Error),
}

impl fmt::Display for ChannelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ChannelError::Timeout => f.write_str("timed out"),
            ChannelError::Busy => f.write_str("channel busy (queue full or too many requests)"),
            ChannelError::Stale {
                generation,
                current,
            } => write!(
                f,
                "stale handle from connection generation {generation} (current {current})"
            ),
            ChannelError::Closed(r) => write!(f, "connection closed: {r:?}"),
            ChannelError::TooLarge { len, max } => {
                write!(
                    f,
                    "payload of {len} bytes exceeds the peer's maximum of {max}"
                )
            }
            ChannelError::Remote(e) => e.fmt(f),
            ChannelError::Handshake(e) => write!(f, "handshake failed: {e}"),
            ChannelError::Frame(e) => e.fmt(f),
            ChannelError::Io(e) => write!(f, "I/O error: {e}"),
        }
    }
}

impl std::error::Error for ChannelError {}

impl From<io::Error> for ChannelError {
    fn from(e: io::Error) -> Self {
        ChannelError::Io(e)
    }
}

impl From<super::frame::ReadError> for ChannelError {
    fn from(e: super::frame::ReadError) -> Self {
        match e {
            super::frame::ReadError::Frame(e) => ChannelError::Frame(e),
            super::frame::ReadError::Io(e) => ChannelError::Io(e),
        }
    }
}
