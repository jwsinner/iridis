//! Host-side runtime sessions: listen, accept the helper, send typed requests, reconcile
//! node events, detach (ADR 0101).

use std::cell::Cell;
use std::io;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

use ide_mix::TrustedProject;
use ide_proc::{CommandSpec, OwnedProcess, Supervisor};

use super::launch::{HelperDist, InjectError, instrument};
use super::nodes::NodeTable;
use super::protocol::{
    self, Applications, CAP_CLAUSE, CAP_DEBUG, CAP_INCREMENTAL, CAP_LIVE, CAP_LOG, CAP_NODE_EVENTS,
    CAP_PROCESSES, CAP_SCRATCH, CAP_SOURCE, CAP_STATE, CAP_STATE_PATH, Children, ChildrenOptions,
    ChildrenUpdate, DeltaBase, ENV_PREFIX, NodeEvent, NodeInfo, NodeSnapshot,
    PROCESSES_DEFAULT_TIMEOUT, PROTOCOL, PROTOCOL_VERSION, PathStep, ProcessList, ProcessOptions,
    ProcessSelection, RuntimeError, SourceInfo, StateOptions, StateSnapshot, Target, method,
};
use super::term::TermTree;
use crate::channel::{
    ChannelConfig, ChannelError, CloseReason, Connection, Encoding, ErrorCode, Incoming, Listener,
    Message, Pending, PriorityEvents, PriorityLane, Requester,
};

/// Extra time the host waits beyond a helper-side timeout before giving up itself.
const MARGIN: Duration = Duration::from_millis(1500);

/// The channel configuration of a runtime session: protocol 2, ETF only, no reconnect.
pub fn channel_config() -> ChannelConfig {
    ChannelConfig {
        env_prefix: ENV_PREFIX,
        protocol: PROTOCOL,
        protocol_versions: (PROTOCOL_VERSION, PROTOCOL_VERSION),
        encodings: &[Encoding::ETF],
        capabilities: CAP_NODE_EVENTS
            | CAP_STATE
            | CAP_PROCESSES
            | CAP_INCREMENTAL
            | CAP_SOURCE
            | CAP_STATE_PATH
            | CAP_DEBUG
            | CAP_SCRATCH
            | CAP_LIVE
            | CAP_LOG
            | CAP_CLAUSE,
        // A dev VM's helper sends few events; never let them stall responses.
        overflow: crate::channel::Overflow::DropNewest,
        allow_reconnect: false,
        // DEBUG events (stops) are never dropped and never wait behind node events or the
        // session's poller (ADR 0530).
        priority: Some(PriorityLane {
            first: method::EV_DEBUG_FIRST,
            last: method::EV_DEBUG_LAST,
            items: DEBUG_LANE_ITEMS,
            bytes: DEBUG_LANE_BYTES,
        }),
        ..ChannelConfig::default()
    }
}

/// Bound of the DEBUG event lane in items (ADR 0530).
pub const DEBUG_LANE_ITEMS: usize = 1024;
/// Bound of the DEBUG event lane in bytes (ADR 0530): eight stops of the helper's largest
/// payload, far above the engine's bounded stops (64 frames, 64 variables of ≤ 480 bytes).
pub const DEBUG_LANE_BYTES: usize = 16 * 1024 * 1024;
/// DEBUG events [`RuntimeSession`] keeps for [`RuntimeSession::take_debug_events`] while
/// nobody has taken the lane; more are counted, not kept.
const DEBUG_BACKLOG: usize = 4096;

/// Listens for one instrumented VM.
#[derive(Debug)]
pub struct RuntimeListener {
    listener: Listener,
}

/// Why attaching failed. In every case the VM keeps running uninstrumented (spec §8.8.1);
/// the helper prints its own reason on the VM's stderr.
#[derive(Debug)]
pub enum AttachError {
    /// The helper did not connect in time (not loaded, VM failed to boot, or blocked).
    NotConnected,
    /// Channel or handshake failure.
    Channel(ChannelError),
    /// The helper connected but its INFO answer failed.
    Info(RuntimeError),
}

impl std::fmt::Display for AttachError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AttachError::NotConnected => f.write_str("the runtime helper did not connect"),
            AttachError::Channel(e) => write!(f, "runtime helper connection failed: {e}"),
            AttachError::Info(e) => write!(f, "runtime helper did not identify the VM: {e}"),
        }
    }
}

impl std::error::Error for AttachError {}

/// Why [`RuntimeListener::launch`] started nothing.
#[derive(Debug)]
pub enum LaunchError {
    /// The working directory is not inside the project `project` trusts, or its trust was
    /// revoked (spec §9.2: runtime sessions run in trusted projects only). Nothing was
    /// spawned.
    Untrusted,
    /// The helper could not be injected into the command.
    Inject(InjectError),
    /// The helper's beams are not in this directory (cache cleaned): nothing was
    /// started, because `-s` with a missing module aborts the VM's boot. Reinstall with
    /// [`HelperDist::install`], or start plain ([`RuntimeRun`](super::RuntimeRun) does).
    HelperMissing(std::path::PathBuf),
    /// The spawn failed.
    Io(io::Error),
}

impl std::fmt::Display for LaunchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LaunchError::Untrusted => f.write_str(
                "this folder is not trusted: trust it to start a runtime session (nothing was \
                 started)",
            ),
            LaunchError::Inject(e) => write!(f, "{e}"),
            LaunchError::HelperMissing(p) => {
                write!(f, "the runtime helper is missing from {}", p.display())
            }
            LaunchError::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for LaunchError {}

impl RuntimeListener {
    /// Binds `127.0.0.1:<ephemeral>` with a fresh one-time token.
    pub fn bind() -> io::Result<RuntimeListener> {
        Ok(RuntimeListener {
            listener: Listener::bind(channel_config())?,
        })
    }

    /// `IRIDIS_RUNTIME_PORT` and `IRIDIS_RUNTIME_TOKEN` for the VM.
    pub fn env_vars(&self) -> [(String, String); 2] {
        self.listener.env_vars()
    }

    /// The underlying channel listener.
    pub fn listener(&self) -> &Listener {
        &self.listener
    }

    /// Starts a development VM with the helper for a **trusted** project: checks that
    /// `project` (the token from the IDE's trust store) is valid and covers `cwd`, injects
    /// the helper into `spec` (an `iex -S mix`, `mix run`, `mix phx.server`, `elixir` or
    /// `erl` command from the project's trusted toolchain), sets `cwd` and spawns it through
    /// the token, so revoking trust lists the VM for stopping (ADR 0131, ADR 0191). Then
    /// [`accept`](Self::accept). This is the crate's only entry point that starts a process.
    pub fn launch(
        &self,
        sup: &Supervisor,
        project: &TrustedProject,
        cwd: &Path,
        spec: CommandSpec,
        dist: &HelperDist,
    ) -> Result<OwnedProcess, LaunchError> {
        if !project.covers(cwd) {
            return Err(LaunchError::Untrusted);
        }
        if !dist.is_complete() {
            // Injecting a missing helper would abort the VM's boot.
            return Err(LaunchError::HelperMissing(dist.ebin().to_path_buf()));
        }
        let spec = self
            .instrument(spec.cwd(cwd), dist)
            .map_err(LaunchError::Inject)?;
        project.spawn(sup, &spec).map_err(|e| {
            if e.kind() == io::ErrorKind::PermissionDenied && !project.is_valid() {
                LaunchError::Untrusted
            } else {
                LaunchError::Io(e)
            }
        })
    }

    /// `spec` with the helper injected (see [`instrument`]). Pure: spawns nothing. Start
    /// the result through [`launch`](Self::launch) (or a [`TrustedProject`]), never for an
    /// untrusted project.
    pub fn instrument(
        &self,
        spec: CommandSpec,
        dist: &HelperDist,
    ) -> Result<CommandSpec, InjectError> {
        instrument(spec, dist, &self.env_vars())
    }

    /// Waits up to `timeout` for the helper, then asks it for the VM's identity.
    pub fn accept(&self, timeout: Duration) -> Result<RuntimeSession, AttachError> {
        let conn = match self.listener.accept(timeout) {
            Ok(c) => c,
            Err(ChannelError::Timeout) => return Err(AttachError::NotConnected),
            Err(e) => return Err(AttachError::Channel(e)),
        };
        let client = RuntimeClient {
            req: conn.requester(),
            caps: conn.welcome().capabilities,
        };
        let info = client
            .info()
            .and_then(PendingReply::wait)
            .map_err(AttachError::Info)?;
        let lane = conn.take_priority_events();
        Ok(RuntimeSession {
            lane,
            conn,
            client,
            info,
            nodes: NodeTable::new(),
            ended: None,
            events: Vec::new(),
            debug_events: Vec::new(),
            debug_overflow: 0,
        })
    }
}

/// A request in flight; decodes its answer when it arrives. Dropping it cancels the request.
#[derive(Debug)]
pub struct PendingReply<T> {
    pending: Pending,
    decode: fn(&Message) -> Result<T, RuntimeError>,
}

/// Where a thread's blocking requests spent their time: waiting for the answers (the VM's
/// work plus the transfer) and decoding them. Summed per thread since the last
/// [`take_reply_times`]; the GUI's refresh breakdown reads it on its worker (P-07).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReplyTimes {
    /// Blocked in [`PendingReply::wait`] until the answer was there.
    pub waited: Duration,
    /// Decoding the answers.
    pub decoded: Duration,
    /// Answers waited for.
    pub replies: u32,
}

thread_local! {
    static REPLY_TIMES: Cell<ReplyTimes> = const {
        Cell::new(ReplyTimes {
            waited: Duration::ZERO,
            decoded: Duration::ZERO,
            replies: 0,
        })
    };
}

/// This thread's [`ReplyTimes`] since the last call, and resets them.
pub fn take_reply_times() -> ReplyTimes {
    REPLY_TIMES.with(|t| t.take())
}

fn note_reply(t0: Instant, answered: Instant) {
    let now = Instant::now();
    REPLY_TIMES.with(|t| {
        let mut r = t.get();
        r.waited += answered - t0;
        r.decoded += now - answered;
        r.replies += 1;
        t.set(r);
    });
}

impl<T> PendingReply<T> {
    /// Blocks until the answer arrives or the host deadline passes.
    pub fn wait(self) -> Result<T, RuntimeError> {
        let t0 = Instant::now();
        let msg = self.pending.wait()?;
        let answered = Instant::now();
        let r = (self.decode)(&msg);
        note_reply(t0, answered);
        r
    }

    /// Non-blocking (for the UI thread): `None` while the answer is outstanding.
    pub fn poll(&mut self) -> Option<Result<T, RuntimeError>> {
        Some(match self.pending.poll()? {
            Ok(msg) => (self.decode)(&msg),
            Err(e) => Err(e.into()),
        })
    }

    /// [`poll`](Self::poll), blocking up to `wait` for the answer (a worker thread that also
    /// watches its own queue).
    pub fn poll_for(&mut self, wait: Duration) -> Option<Result<T, RuntimeError>> {
        Some(match self.pending.poll_for(wait)? {
            Ok(msg) => (self.decode)(&msg),
            Err(e) => Err(e.into()),
        })
    }

    /// Cancels the request.
    pub fn cancel(self) {
        self.pending.cancel();
    }

    /// The child's sequence number of the response, if decoding needs ordering against
    /// events (node list).
    fn wait_with_seq(self) -> Result<(T, u64), RuntimeError> {
        let t0 = Instant::now();
        let msg = self.pending.wait()?;
        let answered = Instant::now();
        let r = (self.decode)(&msg);
        note_reply(t0, answered);
        Ok((r?, msg.seq))
    }
}

/// Cloneable, thread-safe handle for typed requests (all non-blocking; wait or poll the
/// returned [`PendingReply`]).
#[derive(Clone, Debug)]
pub struct RuntimeClient {
    req: Requester,
    /// Capability bits both sides support (WELCOME).
    caps: u64,
}

macro_rules! decoder {
    ($f:path) => {
        |m: &Message| Ok($f(&m.payload)?)
    };
}

impl RuntimeClient {
    pub(crate) fn send<T>(
        &self,
        method: u16,
        payload: &[u8],
        timeout: Duration,
        decode: fn(&Message) -> Result<T, RuntimeError>,
    ) -> Result<PendingReply<T>, RuntimeError> {
        let pending = self.req.request(method, payload, timeout)?;
        Ok(PendingReply { pending, decode })
    }

    /// Identity of the VM (RT-01).
    pub fn info(&self) -> Result<PendingReply<NodeInfo>, RuntimeError> {
        let p = protocol::encode_empty();
        self.send(
            method::INFO,
            &p,
            Duration::from_secs(5) + MARGIN,
            decoder!(protocol::decode_info),
        )
    }

    /// Running applications and their top supervisors.
    pub fn applications(&self) -> Result<PendingReply<Applications>, RuntimeError> {
        let p = protocol::encode_empty();
        self.send(
            method::APPLICATIONS,
            &p,
            Duration::from_secs(5) + MARGIN,
            decoder!(protocol::decode_applications),
        )
    }

    /// One supervisor expansion (bounded, default 500 children).
    pub fn children(
        &self,
        sup: &Target,
        opts: &ChildrenOptions,
    ) -> Result<PendingReply<Children>, RuntimeError> {
        let p = protocol::encode_children(sup, opts, None);
        self.send(
            method::CHILDREN,
            &p,
            opts.timeout * 2 + MARGIN,
            decoder!(protocol::decode_children),
        )
    }

    /// Capability bits both sides support ([`CAP_INCREMENTAL`], [`CAP_SOURCE`], ...).
    pub fn capabilities(&self) -> u64 {
        self.caps
    }

    pub(crate) fn require(&self, cap: u64, what: &str) -> Result<(), RuntimeError> {
        if self.caps & cap == cap {
            Ok(())
        } else {
            let mut m = String::from("the runtime helper does not support ");
            m.push_str(what);
            Err(RuntimeError::NotSupported(m))
        }
    }

    /// An incremental supervisor expansion (ADR 0292): with the [`Children::stamp`] of the
    /// last full answer for this supervisor, an unchanged supervisor answers
    /// [`ChildrenUpdate::Unchanged`] without being called; otherwise (or with `None`) the
    /// answer is the full, fresh expansion.
    pub fn children_if_changed(
        &self,
        sup: &Target,
        opts: &ChildrenOptions,
        stamp: Option<u64>,
    ) -> Result<PendingReply<ChildrenUpdate>, RuntimeError> {
        self.require(CAP_INCREMENTAL, "incremental refresh")?;
        let p = protocol::encode_children(sup, opts, stamp);
        self.send(
            method::CHILDREN,
            &p,
            opts.timeout * 2 + MARGIN,
            decoder!(protocol::decode_children_update),
        )
    }

    /// Incremental process rows (ADR 0292): only rows that changed since `delta.base` on
    /// that stream are sent; see [`ProcessList`] for how to apply the answer (the
    /// [`ProcessTable`](crate::helper::model::ProcessTable) model does it). A base the
    /// helper does not hold gets a full answer (`delta == false`).
    pub fn processes_delta(
        &self,
        sel: &ProcessSelection,
        opts: &ProcessOptions,
        delta: DeltaBase,
    ) -> Result<PendingReply<ProcessList>, RuntimeError> {
        self.require(CAP_INCREMENTAL, "incremental refresh")?;
        let p = protocol::encode_processes(sel, opts, Some(delta));
        self.send(
            method::PROCESSES,
            &p,
            PROCESSES_DEFAULT_TIMEOUT + MARGIN,
            decoder!(protocol::decode_processes),
        )
    }

    /// Process metadata rows (bounded, default 2,000 per refresh).
    pub fn processes(
        &self,
        sel: &ProcessSelection,
        opts: &ProcessOptions,
    ) -> Result<PendingReply<ProcessList>, RuntimeError> {
        let p = protocol::encode_processes(sel, opts, None);
        self.send(
            method::PROCESSES,
            &p,
            PROCESSES_DEFAULT_TIMEOUT + MARGIN,
            decoder!(protocol::decode_processes),
        )
    }

    /// A bounded `sys:get_state` snapshot (explicit request only, RT-03).
    pub fn state(
        &self,
        target: &Target,
        opts: &StateOptions,
    ) -> Result<PendingReply<StateSnapshot>, RuntimeError> {
        let p = protocol::encode_state(target, opts);
        self.send(
            method::STATE,
            &p,
            opts.timeout + MARGIN,
            decoder!(protocol::decode_state),
        )
    }

    /// A bounded snapshot of part of a process's state (ADR 0294): the subterm at `path`
    /// (empty: the whole state) of a **fresh** `sys:get_state`, from element `offset` of
    /// that collection on (0: from the start). Explicit request only, like
    /// [`state`](Self::state). A path that no longer exists fails with
    /// [`RuntimeError::StateChanged`].
    pub fn state_at(
        &self,
        target: &Target,
        opts: &StateOptions,
        path: &[PathStep],
        offset: u64,
    ) -> Result<PendingReply<StateSnapshot>, RuntimeError> {
        if !path.is_empty() || offset > 0 {
            self.require(CAP_STATE_PATH, "partial state snapshots")?;
        }
        let p = protocol::encode_state_at(target, opts, path, offset);
        self.send(
            method::STATE,
            &p,
            opts.timeout + MARGIN,
            decoder!(protocol::decode_state),
        )
    }

    /// Source association of modules and functions (spec §8.8.3, ADR 0295): at most
    /// [`SOURCE_LIMIT`](super::SOURCE_LIMIT) of each (more are ignored). Names are text
    /// (`Elixir.MyApp.Worker`); unknown names come back as not loaded, never as new atoms.
    pub fn source(
        &self,
        modules: &[&str],
        functions: &[(&str, &str, u8)],
    ) -> Result<PendingReply<SourceInfo>, RuntimeError> {
        self.require(CAP_SOURCE, "source association")?;
        let p = protocol::encode_source(modules, functions);
        self.send(
            method::SOURCE,
            &p,
            Duration::from_secs(5) + MARGIN,
            decoder!(protocol::decode_source),
        )
    }

    /// A scratch-VM request (macro viewer, ADR 0500): `payload` is an ETF map, the answer
    /// the decoded term. Needs [`CAP_SCRATCH`]: only a VM started as a scratch VM has it.
    pub(crate) fn scratch(
        &self,
        method: u16,
        payload: &[u8],
        timeout: Duration,
    ) -> Result<PendingReply<TermTree>, RuntimeError> {
        self.require(CAP_SCRATCH, "the macro viewer's scratch methods")?;
        self.send(method, payload, timeout + MARGIN, |m: &Message| {
            Ok(TermTree::decode(&m.payload)?)
        })
    }

    fn nodes(&self) -> Result<PendingReply<NodeSnapshot>, RuntimeError> {
        let p = protocol::encode_empty();
        self.send(
            method::NODES,
            &p,
            Duration::from_secs(5),
            decoder!(protocol::decode_nodes),
        )
    }

    /// Whether the connection is still the live one.
    pub fn is_connected(&self) -> bool {
        self.req.is_current()
    }

    /// A DEBUG request whose answer keeps the helper's sequence number (ADR 0530), so a
    /// session can order it against DEBUG events: `method` in
    /// [`DEBUG_FIRST..=DEBUG_LAST`](method::DEBUG_FIRST), `payload` an ETF map. Only when
    /// [`CAP_DEBUG`] is in [`capabilities`](Self::capabilities).
    pub fn debug_call(
        &self,
        method: u16,
        payload: &[u8],
        timeout: Duration,
    ) -> Result<PendingReply<DebugReply>, RuntimeError> {
        if !(method::DEBUG_FIRST..=method::DEBUG_LAST).contains(&method) {
            return Err(RuntimeError::BadRequest("not a DEBUG method".into()));
        }
        self.send(method, payload, timeout, |m: &Message| {
            Ok(DebugReply {
                seq: m.seq,
                truncated: m.truncated(),
                payload: m.payload.clone(),
            })
        })
    }

    /// The connection generation this handle sends on.
    pub fn generation(&self) -> u32 {
        self.req.generation()
    }

    /// The session (run) ID of the connection.
    pub fn session_id(&self) -> u64 {
        self.req.session_id()
    }

    /// A DEBUG request (ADR 0525): `method` in
    /// [`DEBUG_FIRST..=DEBUG_LAST`](method::DEBUG_FIRST), `payload` an ETF map; the answer is
    /// the response's raw ETF payload. Only when [`CAP_DEBUG`] is in
    /// [`capabilities`](Self::capabilities); the typed debug session is `ide-debug`'s.
    pub fn debug_request(
        &self,
        method: u16,
        payload: &[u8],
        timeout: Duration,
    ) -> Result<PendingReply<Vec<u8>>, RuntimeError> {
        if !(method::DEBUG_FIRST..=method::DEBUG_LAST).contains(&method) {
            return Err(RuntimeError::BadRequest("not a DEBUG method".into()));
        }
        self.send(method, payload, timeout, |m: &Message| {
            Ok(m.payload.clone())
        })
    }
}

/// A DEBUG answer as received ([`RuntimeClient::debug_call`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DebugReply {
    /// The helper's sequence number of the RESPONSE frame (same counter as events).
    pub seq: u64,
    /// The helper bounded the answer.
    pub truncated: bool,
    /// ETF payload.
    pub payload: Vec<u8>,
}

/// The DEBUG event lane of one connection (ADR 0530), from
/// [`RuntimeSession::take_debug_lane`]: stop events arrive here as soon as the reader has
/// them, never dropped and never behind node events. `Send`; consumed by `ide-debug`'s
/// session worker.
#[derive(Debug)]
pub struct DebugLane {
    events: PriorityEvents,
    /// Events received before the lane was taken, oldest first.
    backlog: std::collections::VecDeque<DebugEvent>,
}

impl DebugLane {
    /// See [`PriorityEvents::set_notify`]: runs on the channel's reader thread after each
    /// event and once when the connection ends; must not block.
    pub fn set_notify(&self, f: impl Fn() + Send + Sync + 'static) -> bool {
        self.events.set_notify(f)
    }

    /// The connection generation.
    pub fn generation(&self) -> u32 {
        self.events.generation()
    }

    /// The session (run) ID.
    pub fn session_id(&self) -> u64 {
        self.events.session_id()
    }

    /// Events delivered through the lane so far.
    pub fn delivered(&self) -> u64 {
        self.events.delivered()
    }

    /// The next DEBUG event without blocking: `Ok(None)` when there is none yet, the close
    /// reason once the connection ended and every event was taken.
    pub fn try_recv(&mut self) -> Result<Option<DebugEvent>, RuntimeError> {
        if let Some(e) = self.backlog.pop_front() {
            return Ok(Some(e));
        }
        match self.events.try_recv() {
            Ok(Some(m)) => Ok(Some(DebugEvent::from_message(m))),
            Ok(None) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// The next DEBUG event, waiting up to `timeout` ([`RuntimeError::HostTimeout`]).
    pub fn recv_timeout(&mut self, timeout: Duration) -> Result<DebugEvent, RuntimeError> {
        if let Some(e) = self.backlog.pop_front() {
            return Ok(e);
        }
        match self.events.recv_timeout(timeout) {
            Ok(m) => Ok(DebugEvent::from_message(m)),
            Err(ChannelError::Timeout) => Err(RuntimeError::HostTimeout),
            Err(e) => Err(e.into()),
        }
    }
}

/// A DEBUG event as received: method (`EV_DEBUG_FIRST..=EV_DEBUG_LAST`), the helper's
/// sequence number and the raw ETF payload (decoded by `ide-debug`, DBG-03).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DebugEvent {
    /// Event type.
    pub method: u16,
    /// The helper's sequence number of the frame.
    pub seq: u64,
    /// ETF payload.
    pub payload: Vec<u8>,
}

impl DebugEvent {
    fn from_message(m: Message) -> DebugEvent {
        DebugEvent {
            method: m.method,
            seq: m.seq,
            payload: m.payload,
        }
    }
}

/// One attached VM.
///
/// Owns the connection's receive side: call [`poll_events`](Self::poll_events) (or
/// [`nodes`](Self::nodes)) periodically to fold node events into the [`NodeTable`] and to
/// notice that the VM went away. Requests go through [`client`](Self::client) handles,
/// usable from any thread.
#[derive(Debug)]
pub struct RuntimeSession {
    conn: Connection,
    client: RuntimeClient,
    info: NodeInfo,
    nodes: NodeTable,
    ended: Option<CloseReason>,
    /// Node events received but not yet applied, with their sequence numbers.
    events: Vec<(u64, NodeEvent)>,
    /// DEBUG events received through the incoming queue or the lane, not yet taken.
    debug_events: Vec<DebugEvent>,
    /// DEBUG events not kept because `debug_events` was full.
    debug_overflow: u64,
    /// The DEBUG event lane until [`take_debug_lane`](Self::take_debug_lane).
    lane: Option<PriorityEvents>,
}

impl RuntimeSession {
    /// The VM's identity, as reported at attach.
    pub fn info(&self) -> &NodeInfo {
        &self.info
    }

    /// A request handle (cheap to clone, `Send`).
    pub fn client(&self) -> &RuntimeClient {
        &self.client
    }

    /// The reconciled node list so far.
    pub fn node_table(&self) -> &NodeTable {
        &self.nodes
    }

    /// Why the connection ended, once it has (crashed VM: [`CloseReason::PeerClosed`]).
    pub fn ended(&self) -> Option<&CloseReason> {
        self.ended.as_ref()
    }

    /// Drains incoming items without blocking: node events go into the node table; the end
    /// of the connection is recorded. Returns the number of node events applied.
    pub fn poll_events(&mut self) -> usize {
        self.drain();
        self.apply_events(u64::MAX)
    }

    fn drain(&mut self) {
        while self.ended.is_none() {
            match self.conn.try_recv() {
                Ok(Some(Incoming::Event(m))) => {
                    if (method::EV_DEBUG_FIRST..=method::EV_DEBUG_LAST).contains(&m.method) {
                        // Only once the lane's consumer dropped it (ADR 0530).
                        self.keep_debug_event(DebugEvent::from_message(m));
                        continue;
                    }
                    if (m.method == method::EV_NODE_UP || m.method == method::EV_NODE_DOWN)
                        && let Ok(e) = protocol::decode_node_event(&m.payload)
                    {
                        self.events.push((m.seq, e));
                    }
                    self.conn.recycle(m);
                }
                Ok(Some(Incoming::Request(m))) => {
                    // The helper sends no requests in protocol version 1.
                    let _ = self.conn.respond_error(
                        m.id,
                        ErrorCode::UNKNOWN_METHOD,
                        "the IDE serves no requests",
                        &[],
                    );
                }
                Ok(Some(Incoming::Closed(r))) => self.ended = Some(r),
                Ok(Some(_)) => {}
                Ok(None) => break,
                Err(ChannelError::Closed(r)) => self.ended = Some(r),
                Err(_) => break,
            }
        }
    }

    fn keep_debug_event(&mut self, e: DebugEvent) {
        if self.debug_events.len() < DEBUG_BACKLOG {
            self.debug_events.push(e);
        } else {
            self.debug_overflow += 1;
        }
    }

    /// Drains incoming items without blocking and returns the DEBUG events received so far,
    /// in arrival order (from the lane, while nobody took it with
    /// [`take_debug_lane`](Self::take_debug_lane)). At most 4,096 are kept between calls;
    /// [`debug_events_overflow`](Self::debug_events_overflow) counts the rest.
    pub fn take_debug_events(&mut self) -> Vec<DebugEvent> {
        self.drain();
        if let Some(lane) = self.lane.take() {
            while let Ok(Some(m)) = lane.try_recv() {
                self.keep_debug_event(DebugEvent::from_message(m));
            }
            self.lane = Some(lane);
        }
        std::mem::take(&mut self.debug_events)
    }

    /// DEBUG events [`take_debug_events`](Self::take_debug_events) did not keep.
    pub fn debug_events_overflow(&self) -> u64 {
        self.debug_overflow
    }

    /// The connection's DEBUG event lane (ADR 0530), once: give it to the thread that
    /// keeps the debug model (`ide-debug`). Events received before, and not yet taken with
    /// [`take_debug_events`](Self::take_debug_events), come first.
    pub fn take_debug_lane(&mut self) -> Option<DebugLane> {
        let events = self.lane.take()?;
        self.drain();
        Some(DebugLane {
            events,
            backlog: std::mem::take(&mut self.debug_events).into(),
        })
    }

    fn apply_events(&mut self, before_seq: u64) -> usize {
        let now = SystemTime::now();
        let mut n = 0;
        self.events.retain(|(seq, e)| {
            if *seq < before_seq {
                self.nodes.apply_event(e, now);
                n += 1;
                false
            } else {
                true
            }
        });
        n
    }

    /// Takes a node list snapshot and reconciles it with the events received so far, in
    /// the order the helper sent them (spec §8.8.4).
    pub fn nodes(&mut self) -> Result<&NodeTable, RuntimeError> {
        let (snap, seq) = self.client.nodes()?.wait_with_seq()?;
        // Every event the helper sent before the response is already queued.
        self.drain();
        self.apply_events(seq);
        self.nodes.apply_snapshot(&snap, SystemTime::now());
        self.apply_events(u64::MAX);
        Ok(&self.nodes)
    }

    /// Clean detach: the helper kills its workers, removes its node monitor and closes;
    /// pending requests fail. Returns how the connection ended. A VM that already crashed
    /// returns its close reason.
    pub fn detach(self, timeout: Duration) -> Result<CloseReason, RuntimeError> {
        if let Some(r) = self.ended {
            return Ok(r);
        }
        Ok(self.conn.detach(0, timeout)?)
    }
}
