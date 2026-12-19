//! Host side: listener, authentication, connections, requests and backpressure.
//!
//! Threads per session (ADR 0060): one acceptor (accepts and authenticates, sequentially),
//! and per live connection one reader and one writer. All queues between them are bounded.

use std::cell::{Cell, RefCell};
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, SocketAddrV4, TcpListener, TcpStream};
use std::ops::Deref;
#[allow(clippy::disallowed_types)]
// HOT-OK: pending-request table only, see `Shared::pending`.
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TryRecvError, TrySendError};
use std::sync::{Arc, OnceLock, Weak};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};

use super::error::{ChannelError, CloseReason, ErrorCode, ProtocolError, RemoteError, Side};
use super::frame::{
    self, DEFAULT_MAX_PAYLOAD, FRAME_OVERHEAD, Flags, FrameReader, Header, Kind,
    PRE_AUTH_MAX_PAYLOAD, ReadError, SEQ_OFFSET,
};
use super::handshake::{
    CHANNEL_VERSION, Encoding, HandshakeError, Hello, Token, WELCOME_LEN, Welcome,
    random_session_id,
};

/// Bookkeeping bytes charged per queued item on top of its payload capacity (an estimate of
/// the item and channel slot size), so the byte bound also limits many empty items.
pub const ITEM_OVERHEAD: usize = 64;
/// Payload buffers up to this capacity are recycled into the connection's buffer pool.
/// Bounds the pool's worst case to about 80 buffers × 16 KiB = 1.25 MiB.
pub const POOL_MAX_CAPACITY: usize = 16 * 1024;
/// Buffers the consumer returns to the reader in one hand-over.
const RECYCLE_BATCH: usize = 16;
/// Stacks of recycled buffers in transit to the reader.
const POOL_STACKS: usize = 2;
/// Free buffers the reader keeps locally.
const READER_FREE_MAX: usize = 32;
/// The consumer releases queue charge to the reader at least every this many items (and
/// whenever its current batch is drained).
const RELEASE_EVERY: u64 = 32;
/// Most items the reader hands over in one batch.
const BATCH_MAX: usize = 256;
const BATCH_POOL_LEN: usize = 8;
/// The writer batches small frames into one `write` up to this many bytes.
const WRITE_BATCH: usize = 64 * 1024;
/// Frames at least this large are written directly instead of being copied into the batch.
const WRITE_DIRECT: usize = 16 * 1024;

/// What the reader does when the host-side incoming queue is full (ADR 0062).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overflow {
    /// Stop reading the socket until the consumer catches up. TCP flow control then pushes
    /// back on the child, which blocks or applies its own bound (and sends DROPPED markers).
    /// Lossless; responses queued behind the stalled events wait too. The default: test
    /// results must not be lost.
    Block,
    /// Keep reading; discard events that do not fit and deliver one
    /// [`Incoming::Dropped`] marker (origin [`Side::Host`]) before the next delivered item.
    /// Child requests that do not fit are answered with [`ErrorCode::BUSY`]. Responses are
    /// never dropped (they bypass the queue).
    DropNewest,
}

/// Configuration of one listener (one session). `Default` gives the values from ADR 0061.
#[derive(Clone, Debug)]
pub struct ChannelConfig {
    /// Environment variable prefix: the child gets `<prefix>_PORT` and `<prefix>_TOKEN`.
    /// Different users (formatter, helper) use different prefixes so both can coexist in
    /// one VM.
    pub env_prefix: &'static str,
    /// Application protocol ID the child must announce.
    pub protocol: u16,
    /// Accepted application protocol versions (inclusive).
    pub protocol_versions: (u16, u16),
    /// Accepted payload encodings.
    pub encodings: &'static [Encoding],
    /// Application capability bits the host supports; WELCOME carries `host & child`.
    pub capabilities: u64,
    /// Largest payload the host accepts (default 2 MiB).
    pub max_payload: u32,
    /// Time a new connection has to deliver an authenticated HELLO (default 5 s).
    pub auth_timeout: Duration,
    /// Incoming queue bound, in items (default 1024).
    pub queue_items: usize,
    /// Incoming queue bound, in bytes of payload capacity plus [`ITEM_OVERHEAD`] per item
    /// (default 4 MiB). One item larger than the bound is admitted when the queue is empty.
    pub queue_bytes: usize,
    /// What to do when the incoming queue is full.
    pub overflow: Overflow,
    /// Outgoing queue bound, in frames (default 256). A full queue fails sends with
    /// [`ChannelError::Busy`].
    pub outgoing_frames: usize,
    /// Host → child requests that may be outstanding (default 16). Bounds the memory held
    /// by unconsumed responses to `max_in_flight × max_payload` (ADR 0062).
    pub max_in_flight: u32,
    /// Child → host requests that may be outstanding, advertised in WELCOME (default 16).
    pub max_peer_in_flight: u32,
    /// Accept reconnects with the reconnect token (default true). When false the listener
    /// stops after the first authenticated connection.
    pub allow_reconnect: bool,
    /// Events delivered on their own lane instead of the incoming queue (default none;
    /// ADR 0530): never dropped, never queued behind other items. Take the lane with
    /// [`Connection::take_priority_events`].
    pub priority: Option<PriorityLane>,
}

/// A range of event methods with their own lossless lane (ADR 0530), e.g. the debugger's
/// stop events: [`Overflow::DropNewest`] never applies to them, and they do not wait for
/// the consumer of the incoming queue. When the lane is full the reader stops reading the
/// socket (TCP then pushes back on the child, as [`Overflow::Block`] does) until the lane's
/// consumer catches up; a lane whose consumer dropped it falls back to the incoming queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PriorityLane {
    /// First event method of the lane.
    pub first: u16,
    /// Last event method of the lane (inclusive).
    pub last: u16,
    /// Bound in items.
    pub items: usize,
    /// Bound in bytes of payload capacity plus [`ITEM_OVERHEAD`] per item. One item larger
    /// than the bound is admitted into an empty lane.
    pub bytes: usize,
}

impl PriorityLane {
    fn contains(&self, method: u16) -> bool {
        (self.first..=self.last).contains(&method)
    }
}

impl Default for ChannelConfig {
    fn default() -> Self {
        ChannelConfig {
            env_prefix: "IRIDIS_CHANNEL",
            protocol: 0,
            protocol_versions: (1, 1),
            encodings: &[Encoding::RAW, Encoding::ETF, Encoding::JSON],
            capabilities: 0,
            max_payload: DEFAULT_MAX_PAYLOAD,
            auth_timeout: Duration::from_secs(5),
            queue_items: 1024,
            queue_bytes: 4 * 1024 * 1024,
            overflow: Overflow::Block,
            outgoing_frames: 256,
            max_in_flight: 16,
            max_peer_in_flight: 16,
            allow_reconnect: true,
            priority: None,
        }
    }
}

/// A message received from the child (EVENT, REQUEST or RESPONSE). Return it with
/// [`Connection::recycle`] when done to reuse its buffer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    /// Method or event type.
    pub method: u16,
    /// Request ID (0 for events).
    pub id: u32,
    /// The child's sequence number for this frame.
    pub seq: u64,
    /// Flags (see [`Flags::truncated`]).
    pub flags: Flags,
    /// Payload in the session's encoding.
    pub payload: Vec<u8>,
}

impl Message {
    /// Whether the sender bounded this payload.
    pub fn truncated(&self) -> bool {
        self.flags.truncated()
    }
}

/// An item from the connection's incoming queue, in arrival order.
#[derive(Debug, PartialEq, Eq)]
pub enum Incoming {
    /// An EVENT from the child.
    Event(Message),
    /// A REQUEST from the child; answer with [`Requester::respond`] or
    /// [`Requester::respond_error`] exactly once.
    Request(Message),
    /// The child cancelled its request `id` (it still expects one answer).
    Cancel {
        /// Request ID.
        id: u32,
    },
    /// Messages were discarded: by the child (origin [`Side::Peer`], from a DROPPED frame)
    /// or by the host's [`Overflow::DropNewest`] policy (origin [`Side::Host`]).
    Dropped {
        /// Who discarded them.
        origin: Side,
        /// Method of the discarded messages (0 = mixed or unknown).
        method: u16,
        /// How many.
        count: u64,
    },
    /// Last item: the connection ended.
    Closed(CloseReason),
}

/// Counters for one connection (memory and backpressure tests, diagnostics).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ConnectionStats {
    /// Bytes currently charged to the incoming queue.
    pub queued_bytes: usize,
    /// Highest value `queued_bytes` reached.
    pub peak_queued_bytes: usize,
    /// Events discarded by the host ([`Overflow::DropNewest`]).
    pub dropped_by_host: u64,
    /// Frames received after the handshake.
    pub frames_in: u64,
    /// Times the reader stopped reading because the queue was full ([`Overflow::Block`]).
    pub blocked: u64,
    /// The socket error that ended the connection when it was reported as
    /// [`CloseReason::PeerClosed`] (a reset or abort: the peer went away with data in
    /// flight), for diagnostics. `None` for an orderly close.
    pub peer_close_error: Option<io::ErrorKind>,
}

// ---------------------------------------------------------------------------------------
// Listener and acceptor

struct Session {
    id: u64,
    /// Generation of the newest authenticated connection (0 before the first).
    generation: AtomicU32,
    config: ChannelConfig,
}

/// Listens on `127.0.0.1:<ephemeral>` for one child session.
///
/// Invariants: binds loopback only; at most one token is valid at a time and each is
/// accepted once (the initial token from [`Listener::env_vars`], then the reconnect token
/// from each WELCOME); connections that do not authenticate within
/// [`ChannelConfig::auth_timeout`] are dropped without a reply. Dropping the listener stops
/// accepting; established connections stay up.
pub struct Listener {
    addr: SocketAddr,
    token: Token,
    session: Arc<Session>,
    accepted: Receiver<Connection>,
    stop: Arc<AtomicBool>,
}

impl std::fmt::Debug for Listener {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Listener")
            .field("addr", &self.addr)
            .field("session_id", &self.session.id)
            .finish_non_exhaustive()
    }
}

impl Listener {
    /// Binds `127.0.0.1:0`, draws the session ID and initial token from the OS CSPRNG and
    /// starts the acceptor thread.
    pub fn bind(config: ChannelConfig) -> io::Result<Listener> {
        let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0))?;
        let addr = listener.local_addr()?;
        let token = Token::generate()?;
        let session = Arc::new(Session {
            id: random_session_id()?,
            generation: AtomicU32::new(0),
            config,
        });
        let (tx, rx) = mpsc::sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        let acceptor = Acceptor {
            listener,
            session: session.clone(),
            token: token.clone(),
            accepted: tx,
            stop: stop.clone(),
            current: Weak::new(),
        };
        thread::Builder::new()
            .name("iridis-channel-accept".into())
            .spawn(move || acceptor.run())?;
        Ok(Listener {
            addr,
            token,
            session,
            accepted: rx,
            stop,
        })
    }

    /// The loopback port the child connects to.
    pub fn port(&self) -> u16 {
        self.addr.port()
    }

    /// The listening address (always `127.0.0.1:<port>`).
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Session ID (also the run ID for one-shot users such as the ExUnit formatter).
    pub fn session_id(&self) -> u64 {
        self.session.id
    }

    /// Generation of the newest authenticated connection (0 before the first).
    pub fn generation(&self) -> u32 {
        self.session.generation.load(Ordering::Acquire)
    }

    /// Environment variables for the child: `(<prefix>_PORT, port)` and
    /// `(<prefix>_TOKEN, 64 hex chars)`. The token is single-use: after the first
    /// connection authenticates these values no longer work.
    pub fn env_vars(&self) -> [(String, String); 2] {
        let prefix = self.session.config.env_prefix;
        let mut port_var = String::with_capacity(prefix.len() + 5);
        port_var.push_str(prefix);
        port_var.push_str("_PORT");
        let mut token_var = String::with_capacity(prefix.len() + 6);
        token_var.push_str(prefix);
        token_var.push_str("_TOKEN");
        [
            (port_var, self.port().to_string()),
            (token_var, self.token.as_str().to_owned()),
        ]
    }

    /// Waits up to `timeout` for the next authenticated connection (the first one, or a
    /// reconnect, which supersedes the previous connection). After a connection reports
    /// [`CloseReason::Superseded`], call `accept` again to get its successor; until then the
    /// acceptor holds the successor and accepts nothing else.
    pub fn accept(&self, timeout: Duration) -> Result<Connection, ChannelError> {
        match self.accepted.recv_timeout(timeout) {
            Ok(c) => Ok(c),
            Err(RecvTimeoutError::Timeout) => Err(ChannelError::Timeout),
            Err(RecvTimeoutError::Disconnected) => {
                Err(ChannelError::Handshake(HandshakeError::ListenerClosed))
            }
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // Wake the blocking `accept` so the acceptor sees the flag and exits.
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(200));
    }
}

struct Acceptor {
    listener: TcpListener,
    session: Arc<Session>,
    token: Token,
    accepted: SyncSender<Connection>,
    stop: Arc<AtomicBool>,
    current: Weak<Shared>,
}

impl Acceptor {
    fn run(mut self) {
        loop {
            let stream = match self.listener.accept() {
                Ok((s, _)) => s,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => {
                    // E.g. out of file descriptors: back off instead of spinning.
                    thread::sleep(Duration::from_millis(50));
                    if self.stop.load(Ordering::Acquire) {
                        return;
                    }
                    continue;
                }
            };
            if self.stop.load(Ordering::Acquire) {
                return;
            }
            let Ok(auth) = authenticate(&stream, &self.session.config, &self.token) else {
                // Dropping `stream` closes it: no reply to unauthenticated peers.
                continue;
            };
            match self.welcome(stream, auth) {
                Ok(conn) => {
                    self.current = Arc::downgrade(&conn.req.shared);
                    if self.accepted.send(conn).is_err() {
                        return; // listener dropped
                    }
                    if !self.session.config.allow_reconnect {
                        return;
                    }
                }
                Err(_) => continue,
            }
        }
    }

    /// Consumes the token, supersedes the previous connection and answers WELCOME.
    fn welcome(&mut self, stream: TcpStream, auth: Auth) -> io::Result<Connection> {
        let cfg = &self.session.config;
        let next_token = Token::generate()?;
        let generation = self.session.generation.fetch_add(1, Ordering::AcqRel) + 1;
        // The old token is dead from here on, whether or not WELCOME reaches the child.
        self.token = next_token.clone();
        if let Some(old) = self.current.upgrade() {
            old.superseded_by.store(generation, Ordering::Release);
            let _ = old.stream.shutdown(Shutdown::Both);
        }
        let welcome = Welcome {
            version: auth.version,
            protocol_version: auth.hello.protocol_version,
            max_payload: cfg.max_payload,
            capabilities: cfg.capabilities & auth.hello.capabilities,
            session_id: self.session.id,
            generation,
            max_in_flight: cfg.max_peer_in_flight,
            reconnect_token: next_token,
        };
        let mut payload = Vec::with_capacity(WELCOME_LEN);
        welcome.encode(&mut payload);
        let mut out = Vec::with_capacity(FRAME_OVERHEAD + WELCOME_LEN);
        frame::encode_frame(&mut out, &Header::new(Kind::Welcome), &payload)
            .map_err(io::Error::other)?;
        stream.set_write_timeout(Some(cfg.auth_timeout))?;
        (&stream).write_all(&out)?;
        stream.set_write_timeout(None)?;
        stream.set_read_timeout(None)?;
        let mut reader = auth.reader;
        reader.set_max_payload(cfg.max_payload);
        Connection::start(stream, reader, auth.hello, welcome, self.session.clone())
    }
}

struct Auth {
    hello: Hello,
    version: u16,
    reader: FrameReader,
}

/// Reads with an absolute deadline: each `read` gets the remaining time as its timeout, so
/// a peer trickling bytes cannot extend the authentication window.
struct DeadlineReader<'a> {
    stream: &'a TcpStream,
    deadline: Instant,
}

impl Read for DeadlineReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.stream.set_read_timeout(Some(left))?;
        let mut s = self.stream;
        s.read(buf)
    }
}

fn authenticate(
    stream: &TcpStream,
    cfg: &ChannelConfig,
    token: &Token,
) -> Result<Auth, HandshakeError> {
    let _ = stream.set_nodelay(true);
    let mut src = DeadlineReader {
        stream,
        deadline: Instant::now() + cfg.auth_timeout,
    };
    let mut reader = FrameReader::new(PRE_AUTH_MAX_PAYLOAD);
    let mut payload = Vec::with_capacity(PRE_AUTH_MAX_PAYLOAD as usize);
    let header = match reader.read_frame(&mut src, &mut payload) {
        Ok(Some(h)) => h,
        Ok(None) => return Err(HandshakeError::NotHello),
        Err(ReadError::Io(e))
            if matches!(
                e.kind(),
                io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
            ) =>
        {
            return Err(HandshakeError::AuthTimeout);
        }
        Err(_) => return Err(HandshakeError::NotHello),
    };
    if header.kind != Kind::Hello
        || header.seq != 0
        || header.id != 0
        || header.method != 0
        || header.flags != Flags::NONE
    {
        return Err(HandshakeError::NotHello);
    }
    let hello = Hello::decode(&payload)?;
    if !token.ct_eq(&hello.token) {
        return Err(HandshakeError::BadToken);
    }
    // Authenticated from here: errors get a structured reply (and the token stays valid).
    let lo = hello.min_version.max(1);
    let hi = hello.max_version.min(CHANNEL_VERSION);
    if lo > hi {
        reject(
            stream,
            ErrorCode::UNSUPPORTED_VERSION,
            "no common channel version",
        );
        return Err(HandshakeError::UnsupportedVersion);
    }
    let (pmin, pmax) = cfg.protocol_versions;
    if hello.protocol != cfg.protocol
        || hello.protocol_version < pmin
        || hello.protocol_version > pmax
        || !cfg.encodings.contains(&hello.encoding)
    {
        reject(
            stream,
            ErrorCode::UNSUPPORTED_PROTOCOL,
            "protocol, protocol version or encoding not accepted",
        );
        return Err(HandshakeError::UnsupportedProtocol);
    }
    Ok(Auth {
        hello,
        version: hi,
        reader,
    })
}

fn reject(stream: &TcpStream, code: ErrorCode, message: &str) {
    let mut payload = Vec::new();
    RemoteError::encode(code, message, &[], &mut payload);
    let mut out = Vec::new();
    if frame::encode_frame(&mut out, &Header::new(Kind::Error), &payload).is_ok() {
        let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
        let _ = (&mut &*stream).write_all(&out);
    }
}

// ---------------------------------------------------------------------------------------
// Connection

enum Out {
    Frame(Vec<u8>),
    Close,
}

struct PendingSlot {
    id: u32,
    tx: SyncSender<Result<Message, ChannelError>>,
}

struct Shared {
    session: Arc<Session>,
    generation: u32,
    hello: Hello,
    welcome: Welcome,
    stream: TcpStream,
    out: SyncSender<Out>,
    /// Outstanding host → child requests. Touched once per request and once per response,
    /// never per byte; uncontended in practice (the reader and one requester).
    #[allow(clippy::disallowed_types)] // HOT-OK: see field comment.
    pending: Mutex<PendingTable>,
    next_id: AtomicU32,
    peer_in_flight: AtomicU32,
    close_reason: OnceLock<CloseReason>,
    /// Raw error behind a `PeerClosed` caused by a reset or abort (diagnostics only).
    peer_close_error: OnceLock<io::ErrorKind>,
    superseded_by: AtomicU32,
    detaching: AtomicBool,
    consumer_gone: AtomicBool,
    /// Bytes and items charged to the incoming queue, packed (see [`ITEM_UNIT`]).
    queued: AtomicU64,
    peak_queued_bytes: AtomicUsize,
    dropped_by_host: AtomicU64,
    frames_in: AtomicU64,
    blocked: AtomicU64,
    reader_waiting: AtomicBool,
    reader_thread: OnceLock<Thread>,
    /// Stacks of recycled payload buffers, consumer → reader.
    pool: SyncSender<Vec<Vec<u8>>>,
    /// The priority lane's shared state, when the session has one.
    lane: Option<LaneShared>,
}

/// Shared state of a [`PriorityLane`].
struct LaneShared {
    config: PriorityLane,
    /// Bytes and items charged to the lane, packed like `Shared::queued`.
    queued: AtomicU64,
    /// The consumer dropped its [`PriorityEvents`]: the reader stops routing to the lane.
    gone: AtomicBool,
    /// Called by the reader after each item it puts in the lane, and when the connection
    /// ends. Set once by the consumer.
    notify: OnceLock<Notify>,
    /// Items delivered through the lane (diagnostics).
    delivered: AtomicU64,
}

/// A wake-up callback run on the reader thread; it must not block.
type Notify = Box<dyn Fn() + Send + Sync>;

struct PendingTable {
    /// Set (under the lock) when the reader exits; no registrations after that.
    closed: bool,
    slots: Vec<PendingSlot>,
}

impl Shared {
    #[allow(clippy::disallowed_types)] // HOT-OK: see `Shared::pending`.
    fn pending(&self) -> std::sync::MutexGuard<'_, PendingTable> {
        self.pending.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn current_generation(&self) -> u32 {
        self.session.generation.load(Ordering::Acquire)
    }

    fn ended_error(&self) -> ChannelError {
        let by = self.superseded_by.load(Ordering::Acquire);
        if by != 0 {
            return ChannelError::Stale {
                generation: self.generation,
                current: by,
            };
        }
        ChannelError::Closed(
            self.close_reason
                .get()
                .cloned()
                .unwrap_or(CloseReason::Local),
        )
    }

    fn check(&self) -> Result<(), ChannelError> {
        let current = self.current_generation();
        if current != self.generation {
            return Err(ChannelError::Stale {
                generation: self.generation,
                current,
            });
        }
        if self.close_reason.get().is_some() {
            return Err(self.ended_error());
        }
        Ok(())
    }

    fn encode(&self, header: Header, payload: &[u8]) -> Result<Vec<u8>, ChannelError> {
        let max = self.hello.max_payload;
        if payload.len() > max as usize {
            return Err(ChannelError::TooLarge {
                len: payload.len(),
                max,
            });
        }
        let mut buf = Vec::with_capacity(FRAME_OVERHEAD + payload.len());
        frame::encode_frame(&mut buf, &header, payload).map_err(ChannelError::Frame)?;
        Ok(buf)
    }

    fn send(&self, buf: Vec<u8>) -> Result<(), ChannelError> {
        match self.out.try_send(Out::Frame(buf)) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err(ChannelError::Busy),
            Err(TrySendError::Disconnected(_)) => Err(self.ended_error()),
        }
    }

    fn send_control(&self, header: Header, payload: &[u8]) {
        if let Ok(buf) = self.encode(header, payload) {
            let _ = self.out.try_send(Out::Frame(buf));
        }
    }
}

/// Cloneable, thread-safe handle for sending on one connection generation.
///
/// Invariant: every operation first checks the handle's generation against the session's;
/// after a reconnect all handles of older generations fail with [`ChannelError::Stale`].
#[derive(Clone)]
pub struct Requester {
    shared: Arc<Shared>,
}

impl std::fmt::Debug for Requester {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Requester")
            .field("session_id", &self.shared.session.id)
            .field("generation", &self.shared.generation)
            .finish()
    }
}

impl Requester {
    /// This handle's connection generation.
    pub fn generation(&self) -> u32 {
        self.shared.generation
    }

    /// Session ID.
    pub fn session_id(&self) -> u64 {
        self.shared.session.id
    }

    /// Whether this handle's connection is the session's newest and still open.
    pub fn is_current(&self) -> bool {
        self.shared.check().is_ok()
    }

    /// Sends a REQUEST and returns a handle to wait for its answer within `timeout`.
    /// Fails fast with [`ChannelError::Busy`] when the in-flight limit or outgoing queue is
    /// full (never blocks the caller).
    pub fn request(
        &self,
        method: u16,
        payload: &[u8],
        timeout: Duration,
    ) -> Result<Pending, ChannelError> {
        self.request_with(method, Flags::NONE, payload, timeout)
    }

    /// [`request`](Self::request) with flags (e.g. [`Flags::TRUNCATED`]).
    pub fn request_with(
        &self,
        method: u16,
        flags: Flags,
        payload: &[u8],
        timeout: Duration,
    ) -> Result<Pending, ChannelError> {
        let s = &self.shared;
        s.check()?;
        let id = loop {
            let id = s.next_id.fetch_add(1, Ordering::Relaxed);
            if id != 0 {
                break id;
            }
        };
        let header = Header {
            kind: Kind::Request,
            flags,
            method,
            id,
            seq: 0,
        };
        let buf = s.encode(header, payload)?;
        let (tx, rx) = mpsc::sync_channel(1);
        {
            let mut table = s.pending();
            if table.closed {
                return Err(s.ended_error());
            }
            if table.slots.len() >= s.session.config.max_in_flight as usize {
                return Err(ChannelError::Busy);
            }
            table.slots.push(PendingSlot { id, tx });
        }
        if let Err(e) = s.send(buf) {
            let mut table = s.pending();
            table.slots.retain(|p| p.id != id);
            return Err(e);
        }
        Ok(Pending {
            id,
            deadline: Instant::now() + timeout,
            rx,
            shared: self.shared.clone(),
            done: false,
        })
    }

    /// Sends an EVENT to the child.
    pub fn notify(&self, method: u16, payload: &[u8]) -> Result<(), ChannelError> {
        self.shared.check()?;
        let header = Header {
            kind: Kind::Event,
            flags: Flags::NONE,
            method,
            id: 0,
            seq: 0,
        };
        self.shared.send(self.shared.encode(header, payload)?)
    }

    /// Answers the child's request `id`.
    pub fn respond(&self, id: u32, flags: Flags, payload: &[u8]) -> Result<(), ChannelError> {
        self.shared.check()?;
        let header = Header {
            kind: Kind::Response,
            flags,
            method: 0,
            id,
            seq: 0,
        };
        let buf = self.shared.encode(header, payload)?;
        self.shared.send(buf)?;
        self.answered();
        Ok(())
    }

    /// Answers the child's request `id` with an error.
    pub fn respond_error(
        &self,
        id: u32,
        code: ErrorCode,
        message: &str,
        detail: &[u8],
    ) -> Result<(), ChannelError> {
        self.shared.check()?;
        let mut payload = Vec::with_capacity(4 + message.len() + detail.len());
        RemoteError::encode(code, message, detail, &mut payload);
        let header = Header {
            kind: Kind::Error,
            flags: Flags::NONE,
            method: 0,
            id,
            seq: 0,
        };
        self.shared.send(self.shared.encode(header, &payload)?)?;
        self.answered();
        Ok(())
    }

    fn answered(&self) {
        let _ = self
            .shared
            .peer_in_flight
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_sub(1));
    }
}

/// An outstanding host → child request.
///
/// Dropping it before it completes sends CANCEL. After a timeout the request stays counted
/// against [`ChannelConfig::max_in_flight`] until the child answers (it must answer every
/// request exactly once, also after CANCEL), so a child that never answers runs into
/// [`ChannelError::Busy`] instead of growing the table.
pub struct Pending {
    id: u32,
    deadline: Instant,
    rx: Receiver<Result<Message, ChannelError>>,
    shared: Arc<Shared>,
    done: bool,
}

impl std::fmt::Debug for Pending {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pending")
            .field("id", &self.id)
            .field("generation", &self.shared.generation)
            .finish_non_exhaustive()
    }
}

impl Pending {
    /// The request ID (also the ID a CANCEL carries).
    pub fn id(&self) -> u32 {
        self.id
    }

    /// The connection generation the request was sent on.
    pub fn generation(&self) -> u32 {
        self.shared.generation
    }

    /// Blocks until the answer arrives or the deadline passes. On timeout CANCEL is sent and
    /// [`ChannelError::Timeout`] returned; a reconnect fails it with
    /// [`ChannelError::Stale`].
    pub fn wait(mut self) -> Result<Message, ChannelError> {
        self.done = true;
        let left = self.deadline.saturating_duration_since(Instant::now());
        match self.rx.recv_timeout(left) {
            Ok(r) => r,
            Err(RecvTimeoutError::Timeout) => {
                self.send_cancel();
                Err(ChannelError::Timeout)
            }
            Err(RecvTimeoutError::Disconnected) => Err(self.shared.ended_error()),
        }
    }

    /// Non-blocking: the answer if it has arrived, `Some(Err(Timeout))` (after sending
    /// CANCEL) once the deadline has passed, otherwise `None`. For UI polling. Once it has
    /// returned `Some`, the request is finished and later calls return `Some(Err(Timeout))`.
    pub fn poll(&mut self) -> Option<Result<Message, ChannelError>> {
        if self.done {
            return Some(Err(ChannelError::Timeout));
        }
        match self.rx.try_recv() {
            Ok(r) => {
                self.done = true;
                Some(r)
            }
            Err(TryRecvError::Disconnected) => {
                self.done = true;
                Some(Err(self.shared.ended_error()))
            }
            Err(TryRecvError::Empty) if Instant::now() >= self.deadline => {
                self.done = true;
                self.send_cancel();
                Some(Err(ChannelError::Timeout))
            }
            Err(TryRecvError::Empty) => None,
        }
    }

    /// [`poll`](Self::poll), blocking up to `wait` for the answer: a worker that also
    /// watches its own queue wakes as soon as the answer arrives instead of on its next
    /// poll.
    pub fn poll_for(&mut self, wait: Duration) -> Option<Result<Message, ChannelError>> {
        if self.done {
            return Some(Err(ChannelError::Timeout));
        }
        let left = self.deadline.saturating_duration_since(Instant::now());
        match self.rx.recv_timeout(wait.min(left)) {
            Ok(r) => {
                self.done = true;
                Some(r)
            }
            Err(RecvTimeoutError::Disconnected) => {
                self.done = true;
                Some(Err(self.shared.ended_error()))
            }
            Err(RecvTimeoutError::Timeout) if Instant::now() >= self.deadline => {
                self.done = true;
                self.send_cancel();
                Some(Err(ChannelError::Timeout))
            }
            Err(RecvTimeoutError::Timeout) => None,
        }
    }

    /// Cancels the request (sends CANCEL; the eventual answer is discarded).
    pub fn cancel(mut self) {
        self.done = true;
        self.send_cancel();
    }

    fn send_cancel(&self) {
        if self.shared.check().is_ok() {
            let header = Header {
                kind: Kind::Cancel,
                flags: Flags::NONE,
                method: 0,
                id: self.id,
                seq: 0,
            };
            self.shared.send_control(header, &[]);
        }
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if !self.done {
            self.send_cancel();
        }
    }
}

/// The receiving end of a connection's [`PriorityLane`] (ADR 0530), from
/// [`Connection::take_priority_events`]. `Send`: give it to the thread that consumes the
/// lane. Items arrive in the child's order; the lane ends (disconnected) with the
/// connection.
pub struct PriorityEvents {
    rx: Receiver<Message>,
    shared: Arc<Shared>,
}

impl std::fmt::Debug for PriorityEvents {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PriorityEvents")
            .field("session_id", &self.shared.session.id)
            .field("generation", &self.shared.generation)
            .finish_non_exhaustive()
    }
}

impl PriorityEvents {
    /// Registers the callback the reader runs after each item it puts in the lane and once
    /// when the connection ends (so a consumer waiting elsewhere, e.g. on its own channel,
    /// can drain the lane). It runs on the reader thread and must not block. Only the first
    /// call takes effect; returns whether this one did. Items already in the lane get no
    /// call: drain the lane once after registering.
    pub fn set_notify(&self, f: impl Fn() + Send + Sync + 'static) -> bool {
        let Some(lane) = &self.shared.lane else {
            return false;
        };
        lane.notify.set(Box::new(f)).is_ok()
    }

    /// The connection generation the lane belongs to.
    pub fn generation(&self) -> u32 {
        self.shared.generation
    }

    /// Session ID.
    pub fn session_id(&self) -> u64 {
        self.shared.session.id
    }

    /// Items delivered through the lane so far.
    pub fn delivered(&self) -> u64 {
        self.shared
            .lane
            .as_ref()
            .map_or(0, |l| l.delivered.load(Ordering::Relaxed))
    }

    /// The next item, without blocking: `Ok(None)` when the lane is empty, the connection's
    /// close reason once it ended and the lane is drained.
    pub fn try_recv(&self) -> Result<Option<Message>, ChannelError> {
        match self.rx.try_recv() {
            Ok(m) => Ok(Some(self.release(m))),
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => Err(self.shared.ended_error()),
        }
    }

    /// The next item, waiting up to `timeout` ([`ChannelError::Timeout`]).
    pub fn recv_timeout(&self, timeout: Duration) -> Result<Message, ChannelError> {
        match self.rx.recv_timeout(timeout) {
            Ok(m) => Ok(self.release(m)),
            Err(RecvTimeoutError::Timeout) => Err(ChannelError::Timeout),
            Err(RecvTimeoutError::Disconnected) => Err(self.shared.ended_error()),
        }
    }

    fn release(&self, m: Message) -> Message {
        let s = &self.shared;
        if let Some(lane) = &s.lane {
            lane.queued.fetch_sub(
                charge(m.payload.capacity() + ITEM_OVERHEAD),
                Ordering::SeqCst,
            );
            if s.reader_waiting.load(Ordering::SeqCst)
                && let Some(t) = s.reader_thread.get()
            {
                t.unpark();
            }
        }
        m
    }
}

impl Drop for PriorityEvents {
    fn drop(&mut self) {
        let s = &self.shared;
        if let Some(lane) = &s.lane {
            lane.gone.store(true, Ordering::Release);
            if let Some(t) = s.reader_thread.get() {
                t.unpark();
            }
        }
    }
}

/// One authenticated connection (one generation of the session).
///
/// Receive with [`recv`](Self::recv) from one thread; send from any thread through the
/// [`Requester`] it dereferences to (or a clone from [`requester`](Self::requester)).
/// Dropping it closes the socket.
pub struct Connection {
    req: Requester,
    incoming: Receiver<Vec<Incoming>>,
    /// The batch being consumed, reversed (next item last).
    local: RefCell<Vec<Incoming>>,
    batch_pool: SyncSender<Vec<Incoming>>,
    /// Queue charge of received items not yet released to the reader (packed).
    released: Cell<u64>,
    /// Buffers collected by [`Connection::recycle`], handed to the reader in stacks.
    recycled: RefCell<Vec<Vec<u8>>>,
    /// Empty stacks coming back from the reader.
    empty_stacks: Receiver<Vec<Vec<u8>>>,
    /// The priority lane's receiving end until [`Connection::take_priority_events`].
    lane: RefCell<Option<Receiver<Message>>>,
}

impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connection")
            .field("session_id", &self.req.shared.session.id)
            .field("generation", &self.req.shared.generation)
            .field("agent", &self.req.shared.hello.agent)
            .finish()
    }
}

impl Deref for Connection {
    type Target = Requester;
    fn deref(&self) -> &Requester {
        &self.req
    }
}

impl Connection {
    fn start(
        stream: TcpStream,
        reader: FrameReader,
        hello: Hello,
        welcome: Welcome,
        session: Arc<Session>,
    ) -> io::Result<Connection> {
        let cfg = &session.config;
        let (out_tx, out_rx) = mpsc::sync_channel(cfg.outgoing_frames.max(1));
        // Batches hold at least one item each and the reader enforces the item bound, so a
        // channel of `queue_items` batches never fills.
        let (in_tx, in_rx) = mpsc::sync_channel(cfg.queue_items.max(1));
        let (pool_tx, pool_rx) = mpsc::sync_channel(POOL_STACKS);
        let (stack_tx, stack_rx) = mpsc::sync_channel(POOL_STACKS + 1);
        let (batch_pool_tx, batch_pool_rx) = mpsc::sync_channel(BATCH_POOL_LEN);
        let read_stream = stream.try_clone()?;
        let write_stream = stream.try_clone()?;
        let generation = welcome.generation;
        let (lane, lane_tx, lane_rx) = match cfg.priority {
            Some(config) => {
                let (tx, rx) = mpsc::sync_channel(config.items.max(1));
                let shared = LaneShared {
                    config,
                    queued: AtomicU64::new(0),
                    gone: AtomicBool::new(false),
                    notify: OnceLock::new(),
                    delivered: AtomicU64::new(0),
                };
                (Some(shared), Some(tx), Some(rx))
            }
            None => (None, None, None),
        };
        let shared = Arc::new(Shared {
            session,
            generation,
            hello,
            welcome,
            stream,
            out: out_tx,
            #[allow(clippy::disallowed_types)] // HOT-OK: see `Shared::pending`.
            pending: Mutex::new(PendingTable { closed: false, slots: Vec::new() }),
            next_id: AtomicU32::new(1),
            peer_in_flight: AtomicU32::new(0),
            close_reason: OnceLock::new(),
            peer_close_error: OnceLock::new(),
            superseded_by: AtomicU32::new(0),
            detaching: AtomicBool::new(false),
            consumer_gone: AtomicBool::new(false),
            queued: AtomicU64::new(0),
            peak_queued_bytes: AtomicUsize::new(0),
            dropped_by_host: AtomicU64::new(0),
            frames_in: AtomicU64::new(0),
            blocked: AtomicU64::new(0),
            reader_waiting: AtomicBool::new(false),
            reader_thread: OnceLock::new(),
            pool: pool_tx,
            lane,
        });
        thread::Builder::new()
            .name("iridis-channel-write".into())
            .spawn(move || writer(write_stream, out_rx))?;
        let rs = shared.clone();
        let handle = thread::Builder::new()
            .name("iridis-channel-read".into())
            .spawn(move || {
                ReaderLoop {
                    shared: rs,
                    stream: read_stream,
                    reader,
                    incoming: in_tx,
                    lane: lane_tx,
                    pool: pool_rx,
                    free: Vec::new(),
                    empty_stacks: stack_tx,
                    known: 0,
                    local_charge: 0,
                    batch: Vec::with_capacity(BATCH_MAX),
                    batch_pool: batch_pool_rx,
                    expect_seq: 1,
                    host_dropped: 0,
                    frames_in: 0,
                    peak: 0,
                }
                .run()
            })?;
        let _ = shared.reader_thread.set(handle.thread().clone());
        Ok(Connection {
            req: Requester { shared },
            incoming: in_rx,
            local: RefCell::new(Vec::new()),
            batch_pool: batch_pool_tx,
            released: Cell::new(0),
            recycled: RefCell::new(Vec::with_capacity(RECYCLE_BATCH)),
            empty_stacks: stack_rx,
            lane: RefCell::new(lane_rx),
        })
    }

    /// The receiving end of the session's [`PriorityLane`], once: `None` without a lane or
    /// after the first call. Items of the lane that arrived earlier are waiting in it.
    /// Usable from any thread; dropping it sends later lane events to the incoming queue.
    pub fn take_priority_events(&self) -> Option<PriorityEvents> {
        let rx = self.lane.borrow_mut().take()?;
        Some(PriorityEvents {
            rx,
            shared: self.req.shared.clone(),
        })
    }

    /// A cloneable sending handle for this generation.
    pub fn requester(&self) -> Requester {
        self.req.clone()
    }

    /// The child's HELLO (agent, capabilities, encoding, limits).
    pub fn peer(&self) -> &Hello {
        &self.req.shared.hello
    }

    /// The WELCOME the host sent (version, session, generation, limits).
    pub fn welcome(&self) -> &Welcome {
        &self.req.shared.welcome
    }

    /// Counters for diagnostics and tests.
    pub fn stats(&self) -> ConnectionStats {
        let s = &self.req.shared;
        ConnectionStats {
            queued_bytes: unpack(s.queued.load(Ordering::Acquire)).0,
            peak_queued_bytes: s.peak_queued_bytes.load(Ordering::Acquire),
            dropped_by_host: s.dropped_by_host.load(Ordering::Acquire),
            frames_in: s.frames_in.load(Ordering::Acquire),
            blocked: s.blocked.load(Ordering::Acquire),
            peer_close_error: s.peer_close_error.get().copied(),
        }
    }

    /// Blocks for the next incoming item. After [`Incoming::Closed`] has been returned,
    /// further calls fail with the close reason.
    pub fn recv(&self) -> Result<Incoming, ChannelError> {
        if let Some(item) = self.pop_local() {
            return Ok(item);
        }
        match self.incoming.recv() {
            Ok(batch) => Ok(self.take_batch(batch)),
            Err(_) => Err(self.req.shared.ended_error()),
        }
    }

    /// [`recv`](Self::recv) with a timeout ([`ChannelError::Timeout`]).
    pub fn recv_timeout(&self, timeout: Duration) -> Result<Incoming, ChannelError> {
        if let Some(item) = self.pop_local() {
            return Ok(item);
        }
        match self.incoming.recv_timeout(timeout) {
            Ok(batch) => Ok(self.take_batch(batch)),
            Err(RecvTimeoutError::Timeout) => Err(ChannelError::Timeout),
            Err(RecvTimeoutError::Disconnected) => Err(self.req.shared.ended_error()),
        }
    }

    /// Non-blocking receive: `Ok(None)` when the queue is empty.
    pub fn try_recv(&self) -> Result<Option<Incoming>, ChannelError> {
        if let Some(item) = self.pop_local() {
            return Ok(Some(item));
        }
        match self.incoming.try_recv() {
            Ok(batch) => Ok(Some(self.take_batch(batch))),
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => Err(self.req.shared.ended_error()),
        }
    }

    fn pop_local(&self) -> Option<Incoming> {
        let (item, empty) = {
            let mut local = self.local.borrow_mut();
            let item = local.pop()?;
            (item, local.is_empty())
        };
        Some(self.received(item, empty))
    }

    /// Makes `batch` (never empty) the current one and returns its first item; the previous,
    /// drained batch's buffer goes back to the reader.
    fn take_batch(&self, mut batch: Vec<Incoming>) -> Incoming {
        batch.reverse();
        let first = batch.pop();
        let empty = batch.is_empty();
        let old = std::mem::replace(&mut *self.local.borrow_mut(), batch);
        if old.capacity() > 0 {
            let _ = self.batch_pool.try_send(old);
        }
        match first {
            Some(item) => self.received(item, empty),
            // The reader never sends empty batches.
            None => Incoming::Closed(CloseReason::Local),
        }
    }

    /// Accounts for a received item. Charge is released to the reader lazily (every
    /// [`RELEASE_EVERY`] items, and whenever the current batch is drained, so the reader
    /// can never wait on charge the consumer holds while it waits itself).
    fn received(&self, item: Incoming, batch_drained: bool) -> Incoming {
        let mut r = self.released.get();
        if !matches!(item, Incoming::Closed(_)) {
            r += charge(item_cost(&item));
        }
        if r != 0 && (batch_drained || r >= RELEASE_EVERY * ITEM_UNIT) {
            self.released.set(0);
            let s = &self.req.shared;
            s.queued.fetch_sub(r, Ordering::SeqCst);
            if s.reader_waiting.load(Ordering::SeqCst)
                && let Some(t) = s.reader_thread.get()
            {
                t.unpark();
            }
        } else {
            self.released.set(r);
        }
        item
    }

    /// Returns a message's buffer to the connection's pool, so steady-state receiving does
    /// not allocate. Optional; buffers above [`POOL_MAX_CAPACITY`] are freed. Buffers go
    /// back to the reader in stacks of 16 (one channel operation per stack).
    pub fn recycle(&self, msg: Message) {
        let mut buf = msg.payload;
        if buf.capacity() == 0 || buf.capacity() > POOL_MAX_CAPACITY {
            return;
        }
        buf.clear();
        let mut recycled = self.recycled.borrow_mut();
        recycled.push(buf);
        if recycled.len() >= RECYCLE_BATCH {
            let empty = self
                .empty_stacks
                .try_recv()
                .unwrap_or_else(|_| Vec::with_capacity(RECYCLE_BATCH));
            let full = std::mem::replace(&mut *recycled, empty);
            if let Err(TrySendError::Full(mut full) | TrySendError::Disconnected(mut full)) =
                self.req.shared.pool.try_send(full)
            {
                // Pool saturated: free these buffers, keep the stack.
                full.clear();
                *recycled = full;
            }
        }
    }

    /// Clean detach: sends DETACH with `reason`, waits up to `timeout` for the child's DETACH
    /// (discarding queued items), then closes. Pending requests fail with
    /// [`ChannelError::Closed`]. Returns the close reason; on timeout the socket is closed
    /// anyway and [`ChannelError::Timeout`] returned.
    pub fn detach(self, reason: u16, timeout: Duration) -> Result<CloseReason, ChannelError> {
        let s = &self.req.shared;
        let deadline = Instant::now() + timeout;
        if s.close_reason.get().is_none() {
            s.detaching.store(true, Ordering::Release);
            let header = Header::new(Kind::Detach);
            let buf = s.encode(header, &reason.to_be_bytes())?;
            let mut item = Out::Frame(buf);
            loop {
                match s.out.try_send(item) {
                    Ok(()) => break,
                    Err(TrySendError::Full(back)) if Instant::now() < deadline => {
                        item = back;
                        thread::sleep(Duration::from_millis(1));
                    }
                    Err(_) => break,
                }
            }
        }
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.recv_timeout(left) {
                Ok(Incoming::Closed(r)) => return Ok(r),
                Ok(Incoming::Event(m) | Incoming::Request(m)) => self.recycle(m),
                Ok(_) => {}
                Err(ChannelError::Timeout) => {
                    let _ = s.stream.shutdown(Shutdown::Both);
                    return Err(ChannelError::Timeout);
                }
                Err(ChannelError::Closed(r)) => return Ok(r),
                Err(e) => return Err(e),
            }
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        let s = &self.req.shared;
        s.consumer_gone.store(true, Ordering::Release);
        let _ = s.stream.shutdown(Shutdown::Both);
        if let Some(t) = s.reader_thread.get() {
            t.unpark();
        }
    }
}

/// Unit of the item count in the packed `queued` counter: bytes in the low 40 bits, items
/// above, so the consumer releases both bounds with one atomic operation per item.
const ITEM_UNIT: u64 = 1 << 40;

#[inline]
fn charge(cost: usize) -> u64 {
    cost as u64 + ITEM_UNIT
}

#[inline]
fn unpack(q: u64) -> (usize, usize) {
    ((q & (ITEM_UNIT - 1)) as usize, (q / ITEM_UNIT) as usize)
}

fn item_cost(item: &Incoming) -> usize {
    match item {
        Incoming::Event(m) | Incoming::Request(m) => m.payload.capacity() + ITEM_OVERHEAD,
        Incoming::Cancel { .. } | Incoming::Dropped { .. } => ITEM_OVERHEAD,
        Incoming::Closed(_) => 0,
    }
}

// ---------------------------------------------------------------------------------------
// Reader and writer threads

fn writer(mut stream: TcpStream, rx: Receiver<Out>) {
    let mut seq: u64 = 1; // WELCOME was seq 0
    let mut batch: Vec<u8> = Vec::with_capacity(WRITE_BATCH);
    'outer: while let Ok(first) = rx.recv() {
        let mut next = Some(first);
        let mut close = false;
        while let Some(item) = next {
            match item {
                Out::Close => {
                    close = true;
                    break;
                }
                Out::Frame(mut f) => {
                    f[SEQ_OFFSET..SEQ_OFFSET + 8].copy_from_slice(&seq.to_be_bytes());
                    seq += 1;
                    if f.len() >= WRITE_DIRECT {
                        if !batch.is_empty() {
                            if stream.write_all(&batch).is_err() {
                                break 'outer;
                            }
                            batch.clear();
                        }
                        if stream.write_all(&f).is_err() {
                            break 'outer;
                        }
                    } else {
                        batch.extend_from_slice(&f);
                    }
                }
            }
            if batch.len() >= WRITE_BATCH {
                if stream.write_all(&batch).is_err() {
                    break 'outer;
                }
                batch.clear();
            }
            next = rx.try_recv().ok();
        }
        if !batch.is_empty() {
            if stream.write_all(&batch).is_err() {
                break;
            }
            batch.clear();
        }
        if close {
            break;
        }
    }
    let _ = stream.shutdown(Shutdown::Both);
}

struct ReaderLoop {
    shared: Arc<Shared>,
    stream: TcpStream,
    reader: FrameReader,
    incoming: SyncSender<Vec<Incoming>>,
    /// The priority lane's sending end (`None` without a lane, or once its consumer left).
    lane: Option<SyncSender<Message>>,
    /// Stacks of recycled buffers from the consumer.
    pool: Receiver<Vec<Vec<u8>>>,
    /// Local free buffers (from the pool and from discarded frames).
    free: Vec<Vec<u8>>,
    /// Depleted stacks, returned to the consumer for refilling.
    empty_stacks: SyncSender<Vec<Vec<u8>>>,
    /// Last observed value of `Shared::queued` (an upper bound: the consumer only lowers it).
    known: u64,
    /// Charge of the items in `batch`, published at hand-over.
    local_charge: u64,
    /// Items read since the last hand-over; handed over before any read that may block
    /// (ADR 0062: one channel operation per socket read, not per frame).
    batch: Vec<Incoming>,
    batch_pool: Receiver<Vec<Incoming>>,
    expect_seq: u64,
    host_dropped: u64,
    frames_in: u64,
    peak: usize,
}

enum Step {
    Continue,
    Close(CloseReason),
}

impl ReaderLoop {
    fn run(mut self) {
        let reason = loop {
            if !self.reader.has_frame() && !self.flush() {
                break CloseReason::Local;
            }
            let mut payload = self.buffer();
            let header = match self.reader.read_frame(&mut self.stream, &mut payload) {
                Ok(Some(h)) => h,
                Ok(None) => break self.eof_reason(),
                Err(ReadError::Frame(e)) => break self.violation(ProtocolError::Frame(e)),
                Err(ReadError::Io(e)) => {
                    if self.shared.superseded_by.load(Ordering::Acquire) != 0
                        || self.shared.consumer_gone.load(Ordering::Acquire)
                        || self.shared.detaching.load(Ordering::Acquire)
                    {
                        break self.eof_reason();
                    }
                    // A peer that exits with unread data in its socket (a crashed or killed
                    // VM) makes its OS send RST: that is the peer going away, not an I/O
                    // fault of ours (ADR 0062, revision 1).
                    if matches!(
                        e.kind(),
                        io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted
                    ) {
                        let _ = self.shared.peer_close_error.set(e.kind());
                        break CloseReason::PeerClosed;
                    }
                    break CloseReason::Io(e.kind());
                }
            };
            self.frames_in += 1;
            if header.seq != self.expect_seq {
                break self.violation(ProtocolError::Sequence {
                    expected: self.expect_seq,
                    got: header.seq,
                });
            }
            self.expect_seq += 1;
            match self.dispatch(header, payload) {
                Step::Continue => {}
                Step::Close(r) => break r,
            }
        };
        self.finish(reason);
    }

    fn eof_reason(&self) -> CloseReason {
        let s = &self.shared;
        let by = s.superseded_by.load(Ordering::Acquire);
        if by != 0 {
            CloseReason::Superseded { by_generation: by }
        } else if s.detaching.load(Ordering::Acquire) {
            CloseReason::Detached {
                by: Side::Host,
                reason: 0,
            }
        } else if s.consumer_gone.load(Ordering::Acquire) {
            CloseReason::Local
        } else {
            CloseReason::PeerClosed
        }
    }

    fn violation(&self, e: ProtocolError) -> CloseReason {
        let mut payload = Vec::new();
        let mut msg = String::new();
        let _ = std::fmt::Write::write_fmt(&mut msg, format_args!("{e}"));
        RemoteError::encode(e.code(), &msg, &[], &mut payload);
        self.shared.send_control(Header::new(Kind::Error), &payload);
        CloseReason::Protocol(e)
    }

    fn dispatch(&mut self, h: Header, payload: Vec<u8>) -> Step {
        let unexpected = ProtocolError::Unexpected {
            kind: h.kind as u8,
            id: h.id,
        };
        let msg = |payload| Message {
            method: h.method,
            id: h.id,
            seq: h.seq,
            flags: h.flags,
            payload,
        };
        match h.kind {
            Kind::Response | Kind::Error => {
                if h.id == 0 && h.kind == Kind::Error {
                    let err = RemoteError::decode(&payload).unwrap_or(RemoteError {
                        code: ErrorCode::PROTOCOL,
                        message: String::new(),
                        detail: Vec::new(),
                    });
                    return Step::Close(CloseReason::PeerError(err));
                }
                let slot = {
                    let mut table = self.shared.pending();
                    let pos = table.slots.iter().position(|p| p.id == h.id);
                    pos.map(|i| table.slots.swap_remove(i))
                };
                let Some(slot) = slot else {
                    return Step::Close(self.violation(unexpected));
                };
                let reply = if h.kind == Kind::Response {
                    Ok(msg(payload))
                } else {
                    match RemoteError::decode(&payload) {
                        Some(e) => Err(ChannelError::Remote(e)),
                        None => {
                            let _ = slot.tx.try_send(Err(ChannelError::Remote(RemoteError {
                                code: ErrorCode::PROTOCOL,
                                message: String::new(),
                                detail: Vec::new(),
                            })));
                            return Step::Close(
                                self.violation(ProtocolError::BadPayload { kind: h.kind as u8 }),
                            );
                        }
                    }
                };
                // The waiter may have timed out and gone; that is fine.
                let _ = slot.tx.try_send(reply);
                Step::Continue
            }
            Kind::Event => {
                if h.id != 0 {
                    return Step::Close(self.violation(unexpected));
                }
                if self.lane.is_some()
                    && let Some(l) = &self.shared.lane
                    && l.config.contains(h.method)
                {
                    return self.deliver_priority(msg(payload));
                }
                self.deliver(Incoming::Event(msg(payload)))
            }
            Kind::Request => {
                if h.id == 0 {
                    return Step::Close(self.violation(unexpected));
                }
                let n = self.shared.peer_in_flight.fetch_add(1, Ordering::AcqRel) + 1;
                if n > self.shared.session.config.max_peer_in_flight {
                    return Step::Close(self.violation(ProtocolError::TooManyRequests));
                }
                self.deliver(Incoming::Request(msg(payload)))
            }
            Kind::Cancel => {
                if h.id == 0 || !payload.is_empty() {
                    return Step::Close(self.violation(unexpected));
                }
                self.recycle(payload);
                self.deliver(Incoming::Cancel { id: h.id })
            }
            Kind::Dropped => {
                if payload.len() != 8 {
                    return Step::Close(
                        self.violation(ProtocolError::BadPayload { kind: h.kind as u8 }),
                    );
                }
                let mut c = [0u8; 8];
                c.copy_from_slice(&payload);
                self.recycle(payload);
                self.deliver(Incoming::Dropped {
                    origin: Side::Peer,
                    method: h.method,
                    count: u64::from_be_bytes(c),
                })
            }
            Kind::Detach => {
                let reason = match payload.as_slice() {
                    [a, b] => u16::from_be_bytes([*a, *b]),
                    [] => 0,
                    _ => {
                        return Step::Close(
                            self.violation(ProtocolError::BadPayload { kind: h.kind as u8 }),
                        );
                    }
                };
                if self.shared.detaching.load(Ordering::Acquire) {
                    Step::Close(CloseReason::Detached {
                        by: Side::Host,
                        reason,
                    })
                } else {
                    self.shared
                        .send_control(Header::new(Kind::Detach), &0u16.to_be_bytes());
                    Step::Close(CloseReason::Detached {
                        by: Side::Peer,
                        reason,
                    })
                }
            }
            Kind::Hello | Kind::Welcome => Step::Close(self.violation(unexpected)),
        }
    }

    /// A payload buffer: recycled if one is available.
    fn buffer(&mut self) -> Vec<u8> {
        if let Some(b) = self.free.pop() {
            return b;
        }
        if let Ok(stack) = self.pool.try_recv() {
            let old = std::mem::replace(&mut self.free, stack);
            if old.capacity() > 0 {
                let _ = self.empty_stacks.try_send(old);
            }
            if let Some(b) = self.free.pop() {
                return b;
            }
        }
        Vec::new()
    }

    fn recycle(&mut self, mut buf: Vec<u8>) {
        if buf.capacity() > 0
            && buf.capacity() <= POOL_MAX_CAPACITY
            && self.free.len() < READER_FREE_MAX
        {
            buf.clear();
            self.free.push(buf);
        }
    }

    /// Queues an item under the overflow policy (into the current batch).
    fn deliver(&mut self, item: Incoming) -> Step {
        let step = match self.shared.session.config.overflow {
            Overflow::Block => {
                if self.host_dropped > 0 {
                    let marker = self.take_marker();
                    if !self.push_blocking(marker) {
                        return Step::Close(CloseReason::Local);
                    }
                }
                if self.push_blocking(item) {
                    Step::Continue
                } else {
                    Step::Close(CloseReason::Local)
                }
            }
            Overflow::DropNewest => {
                let (marker_cost, marker_items) = if self.host_dropped > 0 {
                    (ITEM_OVERHEAD, 1)
                } else {
                    (0, 0)
                };
                if !self.fits(item_cost(&item) + marker_cost, 1 + marker_items) {
                    return self.discard(item);
                }
                if self.host_dropped > 0 {
                    let marker = self.take_marker();
                    self.push(marker);
                }
                self.push(item);
                Step::Continue
            }
        };
        if self.batch.len() >= BATCH_MAX && !self.flush() {
            return Step::Close(CloseReason::Local);
        }
        step
    }

    /// Puts an event in the priority lane: at once, never dropped. Waits (without reading
    /// the socket) while the lane is full; falls back to the incoming queue once the lane's
    /// consumer is gone.
    fn deliver_priority(&mut self, m: Message) -> Step {
        let shared = self.shared.clone();
        let Some(lane) = &shared.lane else {
            return self.deliver(Incoming::Event(m));
        };
        let cost = m.payload.capacity() + ITEM_OVERHEAD;
        let fits = |l: &LaneShared| {
            let (bytes, items) = unpack(l.queued.load(Ordering::SeqCst));
            items < l.config.items.max(1) && (items == 0 || bytes + cost <= l.config.bytes)
        };
        if !lane.gone.load(Ordering::Acquire) && !fits(lane) {
            // Whatever the incoming queue's consumer could use goes first.
            if !self.flush() {
                return Step::Close(CloseReason::Local);
            }
            shared.blocked.fetch_add(1, Ordering::Relaxed);
            loop {
                if shared.consumer_gone.load(Ordering::Acquire) {
                    return Step::Close(CloseReason::Local);
                }
                if lane.gone.load(Ordering::Acquire) {
                    break;
                }
                shared.reader_waiting.store(true, Ordering::SeqCst);
                let ok = fits(lane);
                if !ok {
                    thread::park_timeout(Duration::from_millis(50));
                }
                shared.reader_waiting.store(false, Ordering::Release);
                if ok || fits(lane) {
                    break;
                }
            }
        }
        if lane.gone.load(Ordering::Acquire) {
            self.lane = None;
            return self.deliver(Incoming::Event(m));
        }
        let Some(tx) = &self.lane else {
            return self.deliver(Incoming::Event(m));
        };
        lane.queued.fetch_add(charge(cost), Ordering::SeqCst);
        match tx.try_send(m) {
            Ok(()) => {
                lane.delivered.fetch_add(1, Ordering::Relaxed);
                if let Some(n) = lane.notify.get() {
                    n();
                }
                Step::Continue
            }
            // The item bound is below the channel's capacity, so `Full` means the charge
            // and the channel disagree: deliver through the queue rather than lose it.
            Err(TrySendError::Full(m) | TrySendError::Disconnected(m)) => {
                lane.queued.fetch_sub(charge(cost), Ordering::SeqCst);
                self.lane = None;
                self.deliver(Incoming::Event(m))
            }
        }
    }

    fn take_marker(&mut self) -> Incoming {
        let count = std::mem::take(&mut self.host_dropped);
        Incoming::Dropped {
            origin: Side::Host,
            method: 0,
            count,
        }
    }

    /// Drop-mode overflow: count the item (or answer a request with BUSY).
    fn discard(&mut self, item: Incoming) -> Step {
        match item {
            Incoming::Event(m) => {
                self.host_dropped += 1;
                self.shared.dropped_by_host.fetch_add(1, Ordering::Relaxed);
                self.recycle(m.payload);
            }
            Incoming::Request(m) => {
                let mut payload = Vec::new();
                RemoteError::encode(ErrorCode::BUSY, "host queue full", &[], &mut payload);
                let header = Header {
                    kind: Kind::Error,
                    flags: Flags::NONE,
                    method: 0,
                    id: m.id,
                    seq: 0,
                };
                self.shared.send_control(header, &payload);
                let _ = self.shared.peer_in_flight.try_update(
                    Ordering::AcqRel,
                    Ordering::Acquire,
                    |n| n.checked_sub(1),
                );
                self.recycle(m.payload);
            }
            Incoming::Dropped { count, .. } => {
                self.host_dropped += count;
                self.shared
                    .dropped_by_host
                    .fetch_add(count, Ordering::Relaxed);
            }
            Incoming::Cancel { .. } | Incoming::Closed(_) => {}
        }
        Step::Continue
    }

    /// Whether `items` more items costing `cost` bytes fit the queue bounds. One item larger
    /// than the byte bound is admitted into an empty queue.
    ///
    /// Checks against the cached upper bound first and reloads the shared counter only when
    /// that says no, so the common case touches no shared cache line.
    fn fits(&mut self, cost: usize, items: usize) -> bool {
        if self.fits_in(self.known, cost, items) {
            return true;
        }
        self.known = self.shared.queued.load(Ordering::SeqCst);
        self.fits_in(self.known, cost, items)
    }

    fn fits_in(&self, known: u64, cost: usize, items: usize) -> bool {
        let (bytes, queued_items) = unpack(known + self.local_charge);
        let cfg = &self.shared.session.config;
        queued_items + items <= cfg.queue_items.max(1)
            && (queued_items == 0 || bytes + cost <= cfg.queue_bytes)
    }

    /// Charges an item to the bounds and appends it to the batch.
    fn push(&mut self, item: Incoming) {
        self.local_charge += charge(item_cost(&item));
        self.peak = self.peak.max(unpack(self.known + self.local_charge).0);
        self.batch.push(item);
    }

    /// Hands the batch to the consumer. Returns false if the consumer is gone. Never blocks:
    /// the channel holds at most `queue_items` batches of at least one item, and the item
    /// bound is enforced before pushing.
    fn flush(&mut self) -> bool {
        let s = &self.shared;
        s.frames_in.store(self.frames_in, Ordering::Relaxed);
        s.peak_queued_bytes.fetch_max(self.peak, Ordering::Relaxed);
        if self.batch.is_empty() {
            return true;
        }
        // Publish the batch's charge before the consumer can see (and release) it.
        let prev = s.queued.fetch_add(self.local_charge, Ordering::SeqCst);
        self.known = prev + self.local_charge;
        self.local_charge = 0;
        let next = self.batch_pool.try_recv().unwrap_or_default();
        let batch = std::mem::replace(&mut self.batch, next);
        match self.incoming.try_send(batch) {
            Ok(()) => true,
            Err(TrySendError::Full(batch)) => self.incoming.send(batch).is_ok(),
            Err(TrySendError::Disconnected(_)) => false,
        }
    }

    /// Block-mode push: hands over the batch and waits while the bounds are exceeded.
    /// Returns false if the consumer is gone.
    fn push_blocking(&mut self, item: Incoming) -> bool {
        let cost = item_cost(&item);
        if !self.fits(cost, 1) {
            if !self.flush() {
                return false;
            }
            self.shared.blocked.fetch_add(1, Ordering::Relaxed);
            while !self.fits(cost, 1) {
                let s = self.shared.clone();
                if s.consumer_gone.load(Ordering::Acquire) {
                    return false;
                }
                s.reader_waiting.store(true, Ordering::SeqCst);
                // Re-check after announcing the wait, so a consumer that freed space in
                // between is not missed; it unparks us otherwise.
                if !self.fits(cost, 1) {
                    thread::park_timeout(Duration::from_millis(50));
                }
                s.reader_waiting.store(false, Ordering::Release);
            }
        }
        self.push(item);
        true
    }

    fn finish(mut self, reason: CloseReason) {
        let s = self.shared.clone();
        let _ = s.close_reason.set(reason.clone());
        let slots = {
            let mut table = s.pending();
            table.closed = true;
            std::mem::take(&mut table.slots)
        };
        for slot in slots {
            let _ = slot.tx.try_send(Err(s.ended_error()));
        }
        // The lane's consumer learns of the end from the disconnected channel, first: the
        // pushes below may wait for the incoming queue's consumer.
        drop(self.lane.take());
        if let Some(n) = s.lane.as_ref().and_then(|l| l.notify.get()) {
            n();
        }
        if self.host_dropped > 0 {
            let marker = self.take_marker();
            let _ = self.push_blocking(marker);
        }
        // Uncharged: the close notice is never subject to the bounds.
        self.batch.push(Incoming::Closed(reason));
        let _ = self.flush();
        // The writer flushes what is queued (e.g. a final ERROR or DETACH) and closes. If it
        // is stuck on a peer that does not read, close the socket to unblock it.
        if s.out.try_send(Out::Close).is_err()
            || s.consumer_gone.load(Ordering::Acquire)
            || s.superseded_by.load(Ordering::Acquire) != 0
        {
            let _ = s.stream.shutdown(Shutdown::Both);
        }
    }
}
