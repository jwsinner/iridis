//! Child side of the channel in Rust: a blocking, single-threaded client that behaves like
//! the Erlang runtime helper (A-12) and the ExUnit formatter (A-11) will.
//!
//! Used by this crate's tests and benchmarks, by `ide-exunit` tests, and as the executable
//! reference for `docs/protocol/framed-channel.md`. Not used by the IDE itself.

use std::env;
use std::io::{self, Write};
use std::net::{Ipv4Addr, SocketAddrV4, TcpStream};
use std::time::Duration;

use super::error::{ChannelError, ErrorCode, RemoteError};
use super::frame::{self, FRAME_OVERHEAD, Flags, FrameReader, Header, Kind, ReadError};
use super::handshake::{
    CHANNEL_VERSION, Encoding, HELLO_FIXED_LEN, HandshakeError, Hello, TOKEN_LEN, Token, Welcome,
};

/// What the client announces in HELLO.
#[derive(Clone, Debug)]
pub struct ClientOptions {
    /// Lowest channel version spoken.
    pub min_version: u16,
    /// Highest channel version spoken.
    pub max_version: u16,
    /// Application protocol ID.
    pub protocol: u16,
    /// Application protocol version.
    pub protocol_version: u16,
    /// Capability bits.
    pub capabilities: u64,
    /// Largest payload the client accepts.
    pub max_payload: u32,
    /// Payload encoding.
    pub encoding: Encoding,
    /// Agent string.
    pub agent: String,
}

impl Default for ClientOptions {
    fn default() -> Self {
        ClientOptions {
            min_version: CHANNEL_VERSION,
            max_version: CHANNEL_VERSION,
            protocol: 0,
            protocol_version: 1,
            capabilities: 0,
            max_payload: frame::DEFAULT_MAX_PAYLOAD,
            encoding: Encoding::RAW,
            agent: "ide-runtime-test-client".to_owned(),
        }
    }
}

impl ClientOptions {
    /// The HELLO this client sends with `token`.
    pub fn hello(&self, token: &[u8; TOKEN_LEN]) -> Hello {
        Hello {
            min_version: self.min_version,
            max_version: self.max_version,
            protocol: self.protocol,
            protocol_version: self.protocol_version,
            capabilities: self.capabilities,
            max_payload: self.max_payload,
            encoding: self.encoding,
            token: *token,
            agent: self.agent.clone(),
        }
    }
}

/// Encodes a complete HELLO frame (prefix, header, payload) for raw-socket tests.
pub fn hello_frame(token: &[u8; TOKEN_LEN], opts: &ClientOptions) -> Vec<u8> {
    let mut payload = Vec::with_capacity(HELLO_FIXED_LEN + opts.agent.len());
    opts.hello(token).encode(&mut payload);
    let mut out = Vec::with_capacity(FRAME_OVERHEAD + payload.len());
    // HELLO is far below the payload limit.
    let _ = frame::encode_frame(&mut out, &Header::new(Kind::Hello), &payload);
    out
}

/// A connected, authenticated child.
///
/// Sequence numbers are assigned automatically; frames are written immediately by the
/// `send_*` methods, or batched with [`queue`](Self::queue) and [`flush`](Self::flush).
pub struct TestClient {
    stream: TcpStream,
    reader: FrameReader,
    out: Vec<u8>,
    payload: Vec<u8>,
    seq: u64,
    expect_seq: u64,
    welcome: Welcome,
    port: u16,
    opts: ClientOptions,
}

impl std::fmt::Debug for TestClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TestClient")
            .field("port", &self.port)
            .field("welcome", &self.welcome)
            .finish_non_exhaustive()
    }
}

impl TestClient {
    /// Connects to `127.0.0.1:port`, sends HELLO with `token` and waits for WELCOME.
    /// A host ERROR reply becomes [`ChannelError::Remote`]; a silent close (wrong token)
    /// becomes [`ChannelError::Handshake`].
    pub fn connect(
        port: u16,
        token: &str,
        opts: &ClientOptions,
    ) -> Result<TestClient, ChannelError> {
        let token = token.as_bytes();
        let mut tok = [0u8; TOKEN_LEN];
        if token.len() == TOKEN_LEN {
            tok.copy_from_slice(token);
        }
        let mut stream = TcpStream::connect(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port))?;
        stream.set_nodelay(true)?;
        stream.write_all(&hello_frame(&tok, opts))?;
        let mut reader = FrameReader::new(opts.max_payload);
        let mut payload = Vec::new();
        stream.set_read_timeout(Some(Duration::from_secs(10)))?;
        let header = match reader.read_frame(&mut stream, &mut payload) {
            Ok(Some(h)) => h,
            Ok(None) | Err(ReadError::Frame(_)) => {
                return Err(ChannelError::Handshake(HandshakeError::NotWelcome));
            }
            Err(ReadError::Io(e)) if is_reset(&e) => {
                return Err(ChannelError::Handshake(HandshakeError::NotWelcome));
            }
            Err(ReadError::Io(e)) => return Err(ChannelError::Io(e)),
        };
        stream.set_read_timeout(None)?;
        match header.kind {
            Kind::Welcome => {}
            Kind::Error => {
                return Err(match RemoteError::decode(&payload) {
                    Some(e) => ChannelError::Remote(e),
                    None => ChannelError::Handshake(HandshakeError::NotWelcome),
                });
            }
            _ => return Err(ChannelError::Handshake(HandshakeError::NotWelcome)),
        }
        let welcome = Welcome::decode(&payload).map_err(ChannelError::Handshake)?;
        Ok(TestClient {
            stream,
            reader,
            out: Vec::with_capacity(64 * 1024),
            payload,
            seq: 1,
            expect_seq: 1,
            welcome,
            port,
            opts: opts.clone(),
        })
    }

    /// Connects using `<prefix>_PORT` and `<prefix>_TOKEN` from the environment, as the
    /// Erlang helper does.
    pub fn connect_env(prefix: &str, opts: &ClientOptions) -> Result<TestClient, ChannelError> {
        let var = |suffix: &str| {
            let mut name = String::with_capacity(prefix.len() + suffix.len());
            name.push_str(prefix);
            name.push_str(suffix);
            env::var(name).map_err(|e| ChannelError::Io(io::Error::other(e)))
        };
        let port: u16 = var("_PORT")?
            .parse()
            .map_err(|e| ChannelError::Io(io::Error::new(io::ErrorKind::InvalidData, e)))?;
        TestClient::connect(port, &var("_TOKEN")?, opts)
    }

    /// Opens a new connection with the reconnect token from this connection's WELCOME.
    pub fn reconnect(&self) -> Result<TestClient, ChannelError> {
        TestClient::connect(self.port, self.welcome.reconnect_token.as_str(), &self.opts)
    }

    /// The host's WELCOME.
    pub fn welcome(&self) -> &Welcome {
        &self.welcome
    }

    /// The reconnect token (for tests that try to reuse an old token).
    pub fn reconnect_token(&self) -> &Token {
        &self.welcome.reconnect_token
    }

    /// The socket, for raw writes (garbage, oversized frames) and timeouts.
    pub fn stream(&self) -> &TcpStream {
        &self.stream
    }

    /// Next outgoing sequence number.
    pub fn next_seq(&self) -> u64 {
        self.seq
    }

    /// Encodes a frame into the batch buffer (assigning the next sequence number).
    pub fn queue(
        &mut self,
        kind: Kind,
        flags: Flags,
        method: u16,
        id: u32,
        payload: &[u8],
    ) -> Result<(), ChannelError> {
        let header = Header {
            kind,
            flags,
            method,
            id,
            seq: self.seq,
        };
        frame::encode_frame(&mut self.out, &header, payload).map_err(ChannelError::Frame)?;
        self.seq += 1;
        Ok(())
    }

    /// Writes the batch buffer.
    pub fn flush(&mut self) -> io::Result<()> {
        if !self.out.is_empty() {
            self.stream.write_all(&self.out)?;
            self.out.clear();
        }
        Ok(())
    }

    /// Queues and writes one frame.
    pub fn send(
        &mut self,
        kind: Kind,
        flags: Flags,
        method: u16,
        id: u32,
        payload: &[u8],
    ) -> Result<(), ChannelError> {
        self.queue(kind, flags, method, id, payload)?;
        self.flush()?;
        Ok(())
    }

    /// Sends an EVENT.
    pub fn event(&mut self, method: u16, payload: &[u8]) -> Result<(), ChannelError> {
        self.send(Kind::Event, Flags::NONE, method, 0, payload)
    }

    /// Sends a REQUEST with `id` (chosen by the client, ≠ 0).
    pub fn request(&mut self, id: u32, method: u16, payload: &[u8]) -> Result<(), ChannelError> {
        self.send(Kind::Request, Flags::NONE, method, id, payload)
    }

    /// Answers the host's request `id`.
    pub fn respond(&mut self, id: u32, flags: Flags, payload: &[u8]) -> Result<(), ChannelError> {
        self.send(Kind::Response, flags, 0, id, payload)
    }

    /// Answers the host's request `id` with an error.
    pub fn respond_error(
        &mut self,
        id: u32,
        code: ErrorCode,
        message: &str,
    ) -> Result<(), ChannelError> {
        let mut p = Vec::new();
        RemoteError::encode(code, message, &[], &mut p);
        self.send(Kind::Error, Flags::NONE, 0, id, &p)
    }

    /// Sends a DROPPED marker for `count` discarded messages of `method`.
    pub fn dropped(&mut self, method: u16, count: u64) -> Result<(), ChannelError> {
        self.send(Kind::Dropped, Flags::NONE, method, 0, &count.to_be_bytes())
    }

    /// Cancels the client's own request `id`.
    pub fn cancel(&mut self, id: u32) -> Result<(), ChannelError> {
        self.send(Kind::Cancel, Flags::NONE, 0, id, &[])
    }

    /// Sends DETACH with `reason`.
    pub fn detach(&mut self, reason: u16) -> Result<(), ChannelError> {
        self.send(Kind::Detach, Flags::NONE, 0, 0, &reason.to_be_bytes())
    }

    /// Reads the next frame from the host; its payload is in [`payload`](Self::payload).
    /// `Ok(None)` when the host closed the connection. Checks the host's sequence numbers.
    pub fn recv(&mut self) -> Result<Option<Header>, ChannelError> {
        match self.reader.read_frame(&mut self.stream, &mut self.payload) {
            Ok(Some(h)) => {
                if h.seq != self.expect_seq {
                    return Err(ChannelError::Io(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "host sequence number out of order",
                    )));
                }
                self.expect_seq += 1;
                Ok(Some(h))
            }
            Ok(None) => Ok(None),
            Err(ReadError::Io(e)) if is_reset(&e) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// [`recv`](Self::recv) with a read timeout ([`ChannelError::Timeout`]).
    pub fn recv_timeout(&mut self, timeout: Duration) -> Result<Option<Header>, ChannelError> {
        self.stream.set_read_timeout(Some(timeout))?;
        let r = self.recv();
        self.stream.set_read_timeout(None)?;
        match r {
            Err(ChannelError::Io(e))
                if matches!(
                    e.kind(),
                    io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                ) =>
            {
                Err(ChannelError::Timeout)
            }
            r => r,
        }
    }

    /// Payload of the frame last returned by [`recv`](Self::recv).
    pub fn payload(&self) -> &[u8] {
        &self.payload
    }
}

fn is_reset(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::BrokenPipe
    )
}
