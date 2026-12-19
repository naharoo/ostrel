//! A TCP relay a scenario controls: the load balancer in front of a cluster, which can point at other nodes,
//! cut every connection, or swallow what crosses it.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{RwLock, mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::h2_streams::StreamsOpened;
use crate::wait::GRACE;

/// How long the relay gives a backend to accept before it tries the next.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(1);
const CHUNK: usize = 16 * 1024;
/// The longest a relay holds the replies of a connection for the streams its client has yet to open, before it
/// reports what it saw and closes the connection.
const STREAM_GATE_BOUND: Duration = GRACE;

#[derive(Debug)]
struct State {
    /// How long each chunk is kept after it was read before it is written, in both directions.
    delay: Duration,
    backends: Mutex<Vec<SocketAddr>>,
    next: AtomicUsize,
    swallowing: AtomicBool,
    /// Connections accepted at an epoch up to this one are swallowed whatever `swallowing` says.
    swallowing_through: AtomicU64,
    epoch: AtomicU64,
    holding: watch::Sender<bool>,
    /// Taken for reading by a chunk from the moment it finds the relay not holding until it is written, and
    /// for writing by [`Proxy::hold`] once, so that no chunk is half way past the check when it returns.
    passing: RwLock<()>,
    held_commands: AtomicUsize,
    held_replies: AtomicUsize,
    accepted: AtomicUsize,
    swallowed: AtomicUsize,
    cut: watch::Sender<u64>,
    /// How many accepted connections have a backend and answer to a cut.
    relaying: watch::Sender<usize>,
    begin_hold_at: Mutex<Option<Matcher>>,
    /// Whether what a backend sends passes while the relay holds: the hold of a scenario that holds commands alone.
    replies_flowing: AtomicBool,
    observers: Mutex<Vec<Observer>>,
    /// The streams the next connection's client must open before what a backend sends it is forwarded, and how
    /// long the relay waits for them.
    stream_gate: Mutex<Option<(usize, Duration)>>,
    /// What each gate that gave up said, in the order they gave up.
    stalls: Mutex<Vec<String>>,
}

/// What a relay asks of a chunk a client sent.
type ChunkTest = Box<dyn Fn(&[u8]) -> bool + Send + Sync>;

/// What a relay tells of a chunk a client sent.
type ChunkListener = Box<dyn Fn(&[u8]) + Send + Sync>;

/// Decides whether a chunk a client sent is the command a hold begins at, and what the hold keeps back.
struct Matcher {
    matching: ChunkTest,
    replies_flowing: bool,
}

impl std::fmt::Debug for Matcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Matcher")
    }
}

/// Sees every chunk a client sends.
struct Observer(ChunkListener);

impl std::fmt::Debug for Observer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Observer")
    }
}

/// A relay on a loopback port of its own, until it is dropped.
#[derive(Debug)]
pub struct Proxy {
    address: SocketAddr,
    state: Arc<State>,
    accepting: JoinHandle<()>,
}

impl Proxy {
    /// Relays every connection to the next backend that accepts it, in turn.
    pub async fn start(backends: Vec<SocketAddr>) -> std::io::Result<Self> {
        Self::start_delayed(backends, Duration::ZERO).await
    }

    /// As [`Proxy::start`], on a link that keeps every chunk `delay` after it read it, in both directions, as a
    /// slow network does: a chunk is delayed by the time since it was read and not by the chunks ahead of it, so
    /// chunks sent together arrive together, and order and bytes are those of the connection. A connection that
    /// ends is closed after the chunks it still holds were written; a cut loses them.
    pub async fn start_delayed(
        backends: Vec<SocketAddr>,
        delay: Duration,
    ) -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let state = Arc::new(State {
            delay,
            backends: Mutex::new(backends),
            next: AtomicUsize::new(0),
            swallowing: AtomicBool::new(false),
            swallowing_through: AtomicU64::new(0),
            epoch: AtomicU64::new(1),
            holding: watch::channel(false).0,
            passing: RwLock::new(()),
            held_commands: AtomicUsize::new(0),
            held_replies: AtomicUsize::new(0),
            accepted: AtomicUsize::new(0),
            swallowed: AtomicUsize::new(0),
            cut: watch::channel(0).0,
            relaying: watch::channel(0).0,
            begin_hold_at: Mutex::new(None),
            replies_flowing: AtomicBool::new(false),
            observers: Mutex::new(Vec::new()),
            stream_gate: Mutex::new(None),
            stalls: Mutex::new(Vec::new()),
        });
        let accepting = tokio::spawn(accept(listener, Arc::clone(&state)));
        Ok(Self {
            address,
            state,
            accepting,
        })
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }

    pub fn endpoint(&self) -> String {
        format!("http://{}", self.address)
    }

    /// The backends new connections go to from now on. Connections already open stay where they are.
    pub fn point_at(&self, backends: Vec<SocketAddr>) {
        *self
            .state
            .backends
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = backends;
    }

    /// The backends new connections go to now.
    pub fn backends(&self) -> Vec<SocketAddr> {
        self.state
            .backends
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Answers once `connections` connections are relaying, having been accepted and reached a backend and not
    /// yet ended or been cut, so that a [`Proxy::cut_connections`] closes each of them, and at once if they are.
    pub async fn until_relaying(&self, connections: usize) {
        let mut relaying = self.state.relaying.subscribe();
        let _relaying = relaying.wait_for(|relaying| *relaying >= connections).await;
    }

    /// Closes every connection that is open, as a network that drops them does.
    pub fn cut_connections(&self) {
        self.state.cut.send_modify(|generation| *generation += 1);
    }

    /// Reads and drops everything that crosses the open and the new connections, in both directions, and
    /// keeps them open: a link that is half open.
    pub fn swallow(&self) {
        self.state.swallowing.store(true, Ordering::SeqCst);
    }

    /// As [`Proxy::swallow`] for the connections open now alone: the peer of each has gone silent and nothing has
    /// closed them. The connections accepted after this call are relayed as usual.
    pub fn swallow_open_connections(&self) {
        let epoch = self.state.epoch.fetch_add(1, Ordering::SeqCst);
        self.state.swallowing_through.store(epoch, Ordering::SeqCst);
    }

    /// Forwards again.
    pub fn forward(&self) {
        self.state.swallowing.store(false, Ordering::SeqCst);
    }

    /// Stops forwarding without losing anything: from now on a chunk read from either side waits, in order, until
    /// [`Proxy::release`], and a connection that waits reads no more. A link that is stalled, not broken.
    ///
    /// It answers once no chunk can pass: a chunk that found the relay not holding before this was called has
    /// been written by then, so what is forwarded afterwards is what the scenario sends after it. It waits for a
    /// write that the peer does not read to end.
    pub async fn hold(&self) {
        self.state.replies_flowing.store(false, Ordering::SeqCst);
        self.state.holding.send_replace(true);
        drop(self.state.passing.write().await);
    }

    /// Forwards everything until the first chunk a client sends for which `matching` answers true; that chunk
    /// and everything after it, in both directions and on every connection, is then held as by [`Proxy::hold`]
    /// until [`Proxy::release`]. A chunk is what one read of a connection returned, so a command written alone
    /// is one chunk. The hold begins once: after the release, a matching chunk crosses. A call replaces a hold
    /// that has not begun.
    pub fn hold_from(&self, matching: impl Fn(&[u8]) -> bool + Send + Sync + 'static) {
        self.arm(matching, false);
    }

    /// As [`Proxy::hold_from`], but the hold keeps back what clients send alone: what a backend sends, the replies
    /// and what it pushes, still reaches the client.
    pub fn hold_commands_from(&self, matching: impl Fn(&[u8]) -> bool + Send + Sync + 'static) {
        self.arm(matching, true);
    }

    /// As [`Proxy::hold_from`] for a Redis client's connection: `matching` is asked of each command of a chunk, so
    /// a command pipelined behind others, as a multiplexed connection writes them, begins the hold too. A chunk is
    /// held whole: the commands before the matching one in its chunk are held with it, and every chunk before it
    /// has crossed.
    pub fn hold_from_redis_command(
        &self,
        matching: impl Fn(&[u8]) -> bool + Send + Sync + 'static,
    ) {
        self.arm(
            move |chunk| crate::resp::any_command(chunk, &matching),
            false,
        );
    }

    /// As [`Proxy::hold_from_redis_command`], but the hold keeps back what clients send alone, as
    /// [`Proxy::hold_commands_from`] does.
    pub fn hold_redis_commands_from(
        &self,
        matching: impl Fn(&[u8]) -> bool + Send + Sync + 'static,
    ) {
        self.arm(
            move |chunk| crate::resp::any_command(chunk, &matching),
            true,
        );
    }

    fn arm(&self, matching: impl Fn(&[u8]) -> bool + Send + Sync + 'static, replies_flowing: bool) {
        *self
            .state
            .begin_hold_at
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Matcher {
            matching: Box::new(matching),
            replies_flowing,
        });
    }

    /// Holds what a backend sends on the next connection the relay accepts until the client of that connection has
    /// opened `streams` HTTP/2 streams, then forwards it: a client cannot yet know the limits the backend
    /// advertises, as it has not read them. What the client sends crosses all the while, and the connections after
    /// that one are not held.
    ///
    /// A client that has not opened them within the failure bound of the harness is not waited for any longer:
    /// the relay records how many `HEADERS` frames it saw (see [`Proxy::stalls`]) and closes the connection.
    pub fn hold_replies_until_streams_opened(&self, streams: usize) {
        self.hold_replies_until_streams_opened_within(streams, STREAM_GATE_BOUND);
    }

    /// [`Proxy::hold_replies_until_streams_opened`] with a bound of its own, which a test that pins the
    /// bound ends at once with a bound of no time.
    pub fn hold_replies_until_streams_opened_within(&self, streams: usize, bound: Duration) {
        *self
            .state
            .stream_gate
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some((streams, bound));
    }

    /// What every hold that gave up waiting for its client's streams said: how long it waited and how many
    /// `HEADERS` frames it had seen of the ones it wanted.
    pub fn stalls(&self) -> Vec<String> {
        self.state
            .stalls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Calls `observer` with every chunk a client sends from now on, in the order the relay reads them and before
    /// it forwards or holds them.
    pub fn observe(&self, observer: impl Fn(&[u8]) + Send + Sync + 'static) {
        self.state
            .observers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Observer(Box::new(observer)));
    }

    /// Answers once the relay holds, whether by [`Proxy::hold`] or because a chunk matched [`Proxy::hold_from`],
    /// and at once if it holds already.
    pub async fn until_holding(&self) {
        let mut holding = self.state.holding.subscribe();
        let _holding = holding.wait_for(|holding| *holding).await;
    }

    /// Forwards what is held, then everything after it.
    pub fn release(&self) {
        self.state.holding.send_replace(false);
    }

    /// How many chunks the relay has read from clients and is holding now: the commands, one at most per
    /// connection.
    pub fn held_commands(&self) -> usize {
        self.state.held_commands.load(Ordering::SeqCst)
    }

    /// How many chunks the relay has read from backends and is holding now: the replies and what a backend
    /// pushes, one at most per connection.
    pub fn held_replies(&self) -> usize {
        self.state.held_replies.load(Ordering::SeqCst)
    }

    /// How many chunks the relay has read and dropped while swallowing.
    pub fn swallowed(&self) -> usize {
        self.state.swallowed.load(Ordering::SeqCst)
    }

    /// How many connections the relay has accepted.
    pub fn accepted(&self) -> usize {
        self.state.accepted.load(Ordering::SeqCst)
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.accepting.abort();
        self.state.cut.send_modify(|generation| *generation += 1);
    }
}

async fn accept(listener: TcpListener, state: Arc<State>) {
    while let Ok((client, _peer)) = listener.accept().await {
        state.accepted.fetch_add(1, Ordering::SeqCst);
        let gate = state
            .stream_gate
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .map(|(wanted, bound)| Arc::new(StreamGate::new(wanted, bound)));
        let born = state.epoch.load(Ordering::SeqCst);
        tokio::spawn(relay(client, Arc::clone(&state), gate, born));
    }
}

async fn relay(client: TcpStream, state: Arc<State>, gate: Option<Arc<StreamGate>>, born: u64) {
    let Some(backend) = connect_to_a_backend(&state).await else {
        return;
    };
    if !state.delay.is_zero()
        && (client.set_nodelay(true).is_err() || backend.set_nodelay(true).is_err())
    {
        return;
    }
    let (from_client, to_client) = client.into_split();
    let (from_backend, to_backend) = backend.into_split();
    let mut cut = state.cut.subscribe();
    state.relaying.send_modify(|relaying| *relaying += 1);
    tokio::select! {
        () = pump(from_client, to_backend, Toward::Backend, Arc::clone(&state), gate.clone(), born) => {}
        () = pump(from_backend, to_client, Toward::Client, Arc::clone(&state), gate, born) => {}
        _changed = cut.changed() => {}
    }
    state.relaying.send_modify(|relaying| *relaying -= 1);
}

async fn connect_to_a_backend(state: &State) -> Option<TcpStream> {
    let backends = state
        .backends
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    if backends.is_empty() {
        return None;
    }
    let first = state.next.fetch_add(1, Ordering::SeqCst);
    for backend in backends
        .iter()
        .cycle()
        .skip(first % backends.len())
        .take(backends.len())
        .copied()
    {
        if let Ok(stream) = connect(backend).await {
            return Some(stream);
        }
    }
    None
}

/// Why a backend of the relay was skipped.
#[derive(Debug, thiserror::Error)]
enum Unreachable {
    /// It answered the connection with an error, which is how an address nobody listens on answers.
    #[error("the connection failed: {0}")]
    Failed(#[source] std::io::Error),
    /// It did not answer within `CONNECT_TIMEOUT`.
    #[error("the connection timed out")]
    TimedOut,
}

async fn connect(backend: SocketAddr) -> Result<TcpStream, Unreachable> {
    match tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(backend)).await {
        Ok(Ok(stream)) => Ok(stream),
        Ok(Err(error)) => Err(Unreachable::Failed(error)),
        Err(_elapsed) => Err(Unreachable::TimedOut),
    }
}

/// Holds what a backend sends a client until the client has opened the streams a scenario waits for.
struct StreamGate {
    wanted: usize,
    bound: Duration,
    streams: Mutex<StreamsOpened>,
    open: watch::Sender<bool>,
}

impl StreamGate {
    fn new(wanted: usize, bound: Duration) -> Self {
        Self {
            wanted,
            bound,
            streams: Mutex::new(StreamsOpened::new()),
            open: watch::channel(wanted == 0).0,
        }
    }

    fn read(&self, chunk: &[u8]) {
        let mut streams = self.streams.lock().unwrap_or_else(PoisonError::into_inner);
        streams.feed(chunk);
        if streams.opened() >= self.wanted {
            self.open.send_replace(true);
        }
    }

    async fn until_open(&self) -> Result<(), GateStalled> {
        self.until_open_before(tokio::time::sleep(self.bound)).await
    }

    /// Ready when the client has opened the streams, or when `bound` ends first; never both at once: a gate
    /// that is open is open whatever the bound says.
    async fn until_open_before(&self, bound: impl Future<Output = ()>) -> Result<(), GateStalled> {
        let mut open = self.open.subscribe();
        tokio::select! {
            biased;
            _open = open.wait_for(|open| *open) => Ok(()),
            () = bound => Err(self.stalled()),
        }
    }

    fn stalled(&self) -> GateStalled {
        let seen = self
            .streams
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .opened();
        GateStalled {
            seen,
            wanted: self.wanted,
            bound: self.bound,
        }
    }
}

/// Why a gate stopped waiting for its client's streams.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error(
    "the relay held the replies of a connection for {bound:?} and saw {seen} of the {wanted} HEADERS frames it waited for"
)]
struct GateStalled {
    seen: usize,
    wanted: usize,
    bound: Duration,
}

#[derive(Debug, Clone, Copy)]
enum Toward {
    Backend,
    Client,
}

/// Where the chunks of one direction of a connection are written: at once, or after the link's delay. A cut
/// loses the delayed chunks still on their way, as a cut link does.
enum Output {
    Direct(OwnedWriteHalf),
    Delayed(mpsc::UnboundedSender<(Instant, Vec<u8>)>),
}

impl Output {
    fn new(to: OwnedWriteHalf, delay: Duration, mut cut: watch::Receiver<u64>) -> Self {
        if delay.is_zero() {
            return Self::Direct(to);
        }
        let (queue, mut waiting) = mpsc::unbounded_channel::<(Instant, Vec<u8>)>();
        tokio::spawn(async move {
            let mut to = to;
            while let Some((due, chunk)) = waiting.recv().await {
                tokio::select! {
                    () = tokio::time::sleep_until(due) => {}
                    _changed = cut.changed() => return,
                }
                if to.write_all(&chunk).await.is_err() {
                    return;
                }
            }
        });
        Self::Delayed(queue)
    }

    /// Whether the chunk was written, or queued to be.
    async fn write(&mut self, chunk: &[u8], delay: Duration) -> bool {
        match self {
            Self::Direct(to) => to.write_all(chunk).await.is_ok(),
            Self::Delayed(queue) => queue.send((Instant::now() + delay, chunk.to_vec())).is_ok(),
        }
    }
}

async fn pump(
    mut from: OwnedReadHalf,
    to: OwnedWriteHalf,
    toward: Toward,
    state: Arc<State>,
    gate: Option<Arc<StreamGate>>,
    born: u64,
) {
    let mut to = Output::new(to, state.delay, state.cut.subscribe());
    let mut buffer = vec![0_u8; CHUNK];
    loop {
        let Ok(read) = from.read(&mut buffer).await else {
            return;
        };
        if read == 0 {
            return;
        }
        if let (Toward::Backend, Some(chunk)) = (toward, buffer.get(..read)) {
            observe(&state, chunk);
            begin_the_hold_if_it_matches(&state, chunk);
            if let Some(gate) = &gate {
                gate.read(chunk);
            }
        }
        if let (Toward::Client, Some(gate)) = (toward, &gate) {
            let _held = Held::count(&state.held_replies);
            if let Err(stalled) = gate.until_open().await {
                state
                    .stalls
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(stalled.to_string());
                return;
            }
        }
        let passing = loop {
            let passing = state.passing.read().await;
            let flowing =
                matches!(toward, Toward::Client) && state.replies_flowing.load(Ordering::SeqCst);
            if !*state.holding.borrow() || flowing {
                break passing;
            }
            drop(passing);
            wait_while_held(&state, toward).await;
        };
        if state.swallowing.load(Ordering::SeqCst)
            || born <= state.swallowing_through.load(Ordering::SeqCst)
        {
            state.swallowed.fetch_add(1, Ordering::SeqCst);
            continue;
        }
        let Some(chunk) = buffer.get(..read) else {
            return;
        };
        if !to.write(chunk, state.delay).await {
            return;
        }
        drop(passing);
    }
}

fn begin_the_hold_if_it_matches(state: &State, chunk: &[u8]) {
    let mut armed = state
        .begin_hold_at
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(matcher) = armed.take_if(|matcher| (matcher.matching)(chunk)) else {
        return;
    };
    state
        .replies_flowing
        .store(matcher.replies_flowing, Ordering::SeqCst);
    state.holding.send_replace(true);
}

fn observe(state: &State, chunk: &[u8]) {
    for observer in state
        .observers
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
    {
        (observer.0)(chunk);
    }
}

/// Returns once the relay is not holding, counting the chunk the caller holds meanwhile.
async fn wait_while_held(state: &State, toward: Toward) {
    let mut holding = state.holding.subscribe();
    if !*holding.borrow_and_update() {
        return;
    }
    let counter = match toward {
        Toward::Backend => &state.held_commands,
        Toward::Client => &state.held_replies,
    };
    let _held = Held::count(counter);
    let _released = holding.wait_for(|holding| !*holding).await;
}

/// One chunk held, counted until the value goes, however it goes.
struct Held<'a>(&'a AtomicUsize);

impl<'a> Held<'a> {
    fn count(held: &'a AtomicUsize) -> Self {
        held.fetch_add(1, Ordering::SeqCst);
        Self(held)
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

#[cfg(test)]
#[path = "proxy_test.rs"]
mod proxy_test;
