//! Handshake: one-time tokens, HELLO and WELCOME payloads (fixed binary layouts, defined by
//! the channel and independent of the session's payload encoding).

use std::fmt;
use std::hint::black_box;
use std::io;

/// Protocol version spoken by this implementation (the only one so far).
pub const CHANNEL_VERSION: u16 = 1;
/// Magic bytes at the start of every HELLO payload: `"IRCH"`.
pub const HELLO_MAGIC: [u8; 4] = *b"IRCH";
/// Length of a token on the wire and in the environment: 64 lowercase hex characters
/// (32 bytes from the OS CSPRNG, 256 bits).
pub const TOKEN_LEN: usize = 64;
/// HELLO payload length without the agent string.
pub const HELLO_FIXED_LEN: usize = 92;
/// Longest agent string accepted in HELLO.
pub const MAX_AGENT_LEN: usize = 256;
/// WELCOME payload length.
pub const WELCOME_LEN: usize = 96;

/// A one-time session token: 32 random bytes as 64 lowercase hex characters.
///
/// Invariants: always exactly [`TOKEN_LEN`] ASCII hex characters; compared only in constant
/// time ([`Token::ct_eq`]); never printed (`Debug` is redacted).
#[derive(Clone, PartialEq, Eq)]
pub struct Token([u8; TOKEN_LEN]);

impl Token {
    /// Draws a fresh token from the OS CSPRNG.
    pub fn generate() -> io::Result<Token> {
        let mut raw = [0u8; TOKEN_LEN / 2];
        getrandom::fill(&mut raw).map_err(|e| io::Error::other(e.to_string()))?;
        Ok(Token(hex_encode(&raw)))
    }

    /// Parses a token from its hex form (e.g. read from the environment).
    pub fn from_hex(s: &str) -> Option<Token> {
        let b = s.as_bytes();
        if b.len() != TOKEN_LEN || !b.iter().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')) {
            return None;
        }
        let mut t = [0u8; TOKEN_LEN];
        t.copy_from_slice(b);
        Some(Token(t))
    }

    /// The token's 64 ASCII bytes (as sent on the wire).
    pub fn as_bytes(&self) -> &[u8; TOKEN_LEN] {
        &self.0
    }

    /// The token as a string (for the child's environment).
    pub fn as_str(&self) -> &str {
        // Invariant: only ASCII hex digits.
        std::str::from_utf8(&self.0).unwrap_or("")
    }

    /// Constant-time comparison with untrusted bytes: the time taken depends only on the
    /// length of `other`, never on where the first mismatch is.
    pub fn ct_eq(&self, other: &[u8]) -> bool {
        if other.len() != TOKEN_LEN {
            return false;
        }
        let mut diff = 0u8;
        for i in 0..TOKEN_LEN {
            // `black_box` keeps the optimizer from turning the fold into an early exit.
            diff |= black_box(self.0[i] ^ other[i]);
        }
        black_box(diff) == 0
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(<redacted>)")
    }
}

fn hex_encode(raw: &[u8; TOKEN_LEN / 2]) -> [u8; TOKEN_LEN] {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = [0u8; TOKEN_LEN];
    for (i, b) in raw.iter().enumerate() {
        out[2 * i] = HEX[(b >> 4) as usize];
        out[2 * i + 1] = HEX[(b & 0xf) as usize];
    }
    out
}

/// Draws a random 64-bit session ID from the OS CSPRNG (never 0).
pub fn random_session_id() -> io::Result<u64> {
    loop {
        let mut raw = [0u8; 8];
        getrandom::fill(&mut raw).map_err(|e| io::Error::other(e.to_string()))?;
        let id = u64::from_be_bytes(raw);
        if id != 0 {
            return Ok(id);
        }
    }
}

/// Payload encoding of a session, declared by the child in HELLO and checked by the host.
/// The channel itself never looks inside payloads; A-12 decides which encodings are used.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Encoding(pub u8);

impl Encoding {
    /// Raw bytes, meaning defined by the application protocol (tests, benchmarks).
    pub const RAW: Encoding = Encoding(0);
    /// Erlang external term format (`term_to_binary/1`).
    pub const ETF: Encoding = Encoding(1);
    /// UTF-8 JSON.
    pub const JSON: Encoding = Encoding(2);
}

/// Why a HELLO or WELCOME payload was rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HandshakeError {
    /// Payload shorter than the fixed layout, or the agent string is too long.
    BadLength(usize),
    /// HELLO did not start with [`HELLO_MAGIC`].
    BadMagic,
    /// Reserved bytes were not zero.
    Reserved,
    /// Agent string was not UTF-8.
    BadAgent,
    /// The first frame was not a valid HELLO (wrong kind, ID, method or sequence number).
    NotHello,
    /// The host answered with something other than WELCOME.
    NotWelcome,
    /// The token did not match (host side; the connection is dropped without a reply).
    BadToken,
    /// No channel version in common.
    UnsupportedVersion,
    /// Protocol, protocol version or encoding not accepted.
    UnsupportedProtocol,
    /// No authenticated HELLO arrived before the authentication deadline.
    AuthTimeout,
    /// The listener stopped accepting connections.
    ListenerClosed,
}

impl fmt::Display for HandshakeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            HandshakeError::BadLength(n) => return write!(f, "bad handshake payload length {n}"),
            HandshakeError::BadMagic => "HELLO magic mismatch",
            HandshakeError::Reserved => "reserved handshake bytes not zero",
            HandshakeError::BadAgent => "agent string is not UTF-8",
            HandshakeError::NotHello => "first frame is not a HELLO",
            HandshakeError::NotWelcome => "host did not answer with WELCOME",
            HandshakeError::BadToken => "token mismatch",
            HandshakeError::UnsupportedVersion => "no common channel version",
            HandshakeError::UnsupportedProtocol => "protocol, version or encoding not accepted",
            HandshakeError::AuthTimeout => "authentication timed out",
            HandshakeError::ListenerClosed => "listener closed",
        };
        f.write_str(s)
    }
}

impl std::error::Error for HandshakeError {}

/// HELLO payload (child → host, first frame). Layout (big-endian):
///
/// ```text
/// 0  4  magic "IRCH"          24 1  encoding
/// 4  2  min_version           25 3  reserved (0)
/// 6  2  max_version           28 64 token (ASCII hex)
/// 8  2  protocol              92 .. agent (UTF-8, <= 256 bytes)
/// 10 2  protocol_version
/// 12 8  capabilities
/// 20 4  max_payload
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hello {
    /// Lowest channel version the child speaks.
    pub min_version: u16,
    /// Highest channel version the child speaks.
    pub max_version: u16,
    /// Application protocol ID (e.g. ExUnit formatter, runtime helper); assigned by A-11/A-12.
    pub protocol: u16,
    /// Application protocol version.
    pub protocol_version: u16,
    /// Application capability bits the child supports.
    pub capabilities: u64,
    /// Largest payload the child accepts from the host.
    pub max_payload: u32,
    /// Payload encoding the child will use.
    pub encoding: Encoding,
    /// Token as sent (64 bytes; compared in constant time by the host).
    pub token: [u8; TOKEN_LEN],
    /// Free-form identification for diagnostics, e.g. `"iridis_helper/0.1 OTP-27"`.
    pub agent: String,
}

impl Hello {
    /// Appends the encoded payload to `out`.
    pub fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&HELLO_MAGIC);
        out.extend_from_slice(&self.min_version.to_be_bytes());
        out.extend_from_slice(&self.max_version.to_be_bytes());
        out.extend_from_slice(&self.protocol.to_be_bytes());
        out.extend_from_slice(&self.protocol_version.to_be_bytes());
        out.extend_from_slice(&self.capabilities.to_be_bytes());
        out.extend_from_slice(&self.max_payload.to_be_bytes());
        out.push(self.encoding.0);
        out.extend_from_slice(&[0, 0, 0]);
        out.extend_from_slice(&self.token);
        let agent = self.agent.as_bytes();
        out.extend_from_slice(&agent[..agent.len().min(MAX_AGENT_LEN)]);
    }

    /// Decodes and validates a HELLO payload (the token is checked by the caller).
    pub fn decode(p: &[u8]) -> Result<Hello, HandshakeError> {
        if p.len() < HELLO_FIXED_LEN || p.len() > HELLO_FIXED_LEN + MAX_AGENT_LEN {
            return Err(HandshakeError::BadLength(p.len()));
        }
        if p[0..4] != HELLO_MAGIC {
            return Err(HandshakeError::BadMagic);
        }
        if p[25..28] != [0, 0, 0] {
            return Err(HandshakeError::Reserved);
        }
        let mut token = [0u8; TOKEN_LEN];
        token.copy_from_slice(&p[28..92]);
        let agent = std::str::from_utf8(&p[92..]).map_err(|_| HandshakeError::BadAgent)?;
        Ok(Hello {
            min_version: be16(p, 4),
            max_version: be16(p, 6),
            protocol: be16(p, 8),
            protocol_version: be16(p, 10),
            capabilities: be64(p, 12),
            max_payload: be32(p, 20),
            encoding: Encoding(p[24]),
            token,
            agent: agent.to_owned(),
        })
    }
}

/// WELCOME payload (host → child). Layout (big-endian, 96 bytes):
///
/// ```text
/// 0  2  version (chosen channel version)   16 8  session_id
/// 2  2  protocol_version (accepted)        24 4  generation
/// 4  4  max_payload (host's receive limit) 28 4  max_in_flight (child → host requests)
/// 8  8  capabilities (host ∩ child)        32 64 reconnect token (ASCII hex)
/// ```
#[derive(Clone, PartialEq, Eq)]
pub struct Welcome {
    /// Channel version both sides use from now on.
    pub version: u16,
    /// Accepted application protocol version.
    pub protocol_version: u16,
    /// Largest payload the host accepts.
    pub max_payload: u32,
    /// Capabilities in effect: the host's set intersected with the child's.
    pub capabilities: u64,
    /// Session (run) ID: stable across reconnects of the same child.
    pub session_id: u64,
    /// Connection generation: 1 for the first connection, +1 per reconnect.
    pub generation: u32,
    /// Requests the child may have outstanding towards the host.
    pub max_in_flight: u32,
    /// Single-use token for the next reconnect (keep in memory only).
    pub reconnect_token: Token,
}

impl fmt::Debug for Welcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Welcome")
            .field("version", &self.version)
            .field("protocol_version", &self.protocol_version)
            .field("max_payload", &self.max_payload)
            .field("capabilities", &self.capabilities)
            .field("session_id", &self.session_id)
            .field("generation", &self.generation)
            .field("max_in_flight", &self.max_in_flight)
            .finish_non_exhaustive()
    }
}

impl Welcome {
    /// Appends the encoded payload to `out`.
    pub fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.version.to_be_bytes());
        out.extend_from_slice(&self.protocol_version.to_be_bytes());
        out.extend_from_slice(&self.max_payload.to_be_bytes());
        out.extend_from_slice(&self.capabilities.to_be_bytes());
        out.extend_from_slice(&self.session_id.to_be_bytes());
        out.extend_from_slice(&self.generation.to_be_bytes());
        out.extend_from_slice(&self.max_in_flight.to_be_bytes());
        out.extend_from_slice(self.reconnect_token.as_bytes());
    }

    /// Decodes a WELCOME payload.
    pub fn decode(p: &[u8]) -> Result<Welcome, HandshakeError> {
        if p.len() != WELCOME_LEN {
            return Err(HandshakeError::BadLength(p.len()));
        }
        let token = std::str::from_utf8(&p[32..96])
            .ok()
            .and_then(Token::from_hex)
            .ok_or(HandshakeError::BadLength(p.len()))?;
        Ok(Welcome {
            version: be16(p, 0),
            protocol_version: be16(p, 2),
            max_payload: be32(p, 4),
            capabilities: be64(p, 8),
            session_id: be64(p, 16),
            generation: be32(p, 24),
            max_in_flight: be32(p, 28),
            reconnect_token: token,
        })
    }
}

fn be16(p: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([p[at], p[at + 1]])
}

fn be32(p: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([p[at], p[at + 1], p[at + 2], p[at + 3]])
}

fn be64(p: &[u8], at: usize) -> u64 {
    let mut b = [0u8; 8];
    b.copy_from_slice(&p[at..at + 8]);
    u64::from_be_bytes(b)
}

#[cfg(test)]
#[allow(clippy::disallowed_macros)] // HOT-OK: test code, not a hot path.
mod tests {
    use super::*;

    #[test]
    fn tokens_are_hex_unique_and_compare() {
        let a = Token::generate().unwrap();
        let b = Token::generate().unwrap();
        assert_ne!(a, b);
        assert_eq!(a.as_str().len(), TOKEN_LEN);
        assert!(Token::from_hex(a.as_str()).is_some());
        assert!(a.ct_eq(a.as_bytes()));
        assert!(!a.ct_eq(b.as_bytes()));
        assert!(!a.ct_eq(&a.as_bytes()[..63]));
        let mut flipped = *a.as_bytes();
        flipped[63] ^= 1;
        assert!(!a.ct_eq(&flipped));
        assert_eq!(format!("{a:?}"), "Token(<redacted>)");
        assert!(Token::from_hex("ABCD").is_none());
    }

    #[test]
    fn hello_and_welcome_round_trip() {
        let t = Token::generate().unwrap();
        let h = Hello {
            min_version: 1,
            max_version: 3,
            protocol: 7,
            protocol_version: 2,
            capabilities: 0xdead_beef,
            max_payload: 1 << 20,
            encoding: Encoding::ETF,
            token: *t.as_bytes(),
            agent: "test/1".to_owned(),
        };
        let mut out = Vec::new();
        h.encode(&mut out);
        assert_eq!(out.len(), HELLO_FIXED_LEN + 6);
        assert_eq!(Hello::decode(&out).unwrap(), h);
        out[0] = b'X';
        assert_eq!(Hello::decode(&out), Err(HandshakeError::BadMagic));

        let w = Welcome {
            version: 1,
            protocol_version: 2,
            max_payload: 99,
            capabilities: 3,
            session_id: 42,
            generation: 2,
            max_in_flight: 16,
            reconnect_token: t,
        };
        let mut out = Vec::new();
        w.encode(&mut out);
        assert_eq!(out.len(), WELCOME_LEN);
        assert_eq!(Welcome::decode(&out).unwrap(), w);
    }
}
