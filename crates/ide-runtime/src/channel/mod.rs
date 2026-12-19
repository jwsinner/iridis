//! Framed channel between the IDE (host) and a child BEAM VM (spec §8.5): loopback TCP,
//! one-time token, length-prefixed frames. Shared by the ExUnit formatter (spec §8.7, A-11)
//! and the runtime helper (spec §8.8, A-12); free of either's specifics.
//!
//! Wire format: `docs/protocol/framed-channel.md`. Decisions: ADR 0060 (threads), 0061
//! (frame layout, limits, handshake, tokens), 0062 (backpressure, reconnect).
//!
//! # Lifecycle
//!
//! 1. [`Listener::bind`] listens on `127.0.0.1:<ephemeral>` and draws a session ID and a
//!    one-time token from the OS CSPRNG. Pass [`Listener::env_vars`] to the child.
//! 2. The child connects and sends HELLO (version range, protocol, capabilities, token) as
//!    its first frame. Wrong token, no HELLO within [`ChannelConfig::auth_timeout`], or any
//!    other first frame: the socket is closed without a reply.
//! 3. The host answers WELCOME (version, session ID, generation, limits, a fresh reconnect
//!    token) and [`Listener::accept`] returns a [`Connection`].
//! 4. Requests ([`Requester::request`] → [`Pending`]), events and DROPPED markers flow in
//!    both directions; every frame carries a per-direction sequence number.
//! 5. [`Connection::detach`] (or a DETACH from the child) ends the connection cleanly. A
//!    reconnect with the reconnect token supersedes the connection: its generation becomes
//!    stale and every handle of it fails with [`ChannelError::Stale`].
//!
//! # Example
//!
//! ```
//! use std::time::Duration;
//! use ide_runtime::channel::{ChannelConfig, Incoming, Listener};
//! use ide_runtime::channel::client::{ClientOptions, TestClient};
//!
//! let listener = Listener::bind(ChannelConfig::default())?;
//! let [(_, port), (_, token)] = listener.env_vars(); // pass to the child's environment
//!
//! // The child (here the Rust test client, normally the Erlang helper):
//! let child = std::thread::spawn(move || {
//!     let mut c = TestClient::connect(port.parse().unwrap(), &token, &ClientOptions::default())?;
//!     c.event(7, b"hello")?;
//!     let h = c.recv()?.expect("request");          // a host request ...
//!     c.respond(h.id, Default::default(), b"pong")  // ... answered
//! });
//!
//! let conn = listener.accept(Duration::from_secs(5))?;
//! match conn.recv()? {
//!     Incoming::Event(m) => assert_eq!((m.method, &m.payload[..]), (7, &b"hello"[..])),
//!     other => panic!("{other:?}"),
//! }
//! let reply = conn.request(1, b"ping", Duration::from_secs(5))?.wait()?;
//! assert_eq!(reply.payload, b"pong");
//! child.join().unwrap()?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

pub mod client;
mod error;
pub mod frame;
mod handshake;
mod host;

pub use error::{ChannelError, CloseReason, ErrorCode, ProtocolError, RemoteError, Side};
pub use frame::{Flags, FrameError, FrameReader, Header, Kind};
pub use handshake::{
    CHANNEL_VERSION, Encoding, HELLO_FIXED_LEN, HELLO_MAGIC, HandshakeError, Hello, MAX_AGENT_LEN,
    TOKEN_LEN, Token, WELCOME_LEN, Welcome,
};
pub use host::{
    ChannelConfig, Connection, ConnectionStats, ITEM_OVERHEAD, Incoming, Listener, Message,
    Overflow, POOL_MAX_CAPACITY, Pending, PriorityEvents, PriorityLane, Requester,
};
