//! A TCP forwarder between a node and a server that a test cuts, refuses, parks, silences, freezes and points
//! elsewhere, so that a connection is lost, kept down, let back one at a time, left answering nothing and sent to a
//! place where `LISTEN` does not work at the moments the test says.

use std::io;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, watch};
use tokio::task::{AbortHandle, JoinHandle};

struct State {
    upstream: Mutex<String>,
    refusing: AtomicBool,
    silencing: AtomicBool,
    accepted: AtomicUsize,
    forwarding: Mutex<Vec<AbortHandle>>,
    frozen: watch::Sender<bool>,
    parking: AtomicBool,
    parked: AtomicUsize,
    gate: Semaphore,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) struct Proxy {
    address: SocketAddr,
    state: Arc<State>,
    accepting: JoinHandle<()>,
}

impl Proxy {
    /// A forwarder to `upstream` (`host:port`) that listens on a free port of the loopback address.
    pub(crate) async fn start(upstream: &str) -> io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let state = Arc::new(State {
            upstream: Mutex::new(upstream.to_owned()),
            refusing: AtomicBool::new(false),
            silencing: AtomicBool::new(false),
            accepted: AtomicUsize::new(0),
            forwarding: Mutex::new(Vec::new()),
            frozen: watch::channel(false).0,
            parking: AtomicBool::new(false),
            parked: AtomicUsize::new(0),
            gate: Semaphore::new(0),
        });
        let accepting = tokio::spawn(accept(listener, Arc::clone(&state)));
        Ok(Self {
            address,
            state,
            accepting,
        })
    }

    /// Where to connect to reach the proxy, as `host:port`.
    pub(crate) fn address(&self) -> String {
        self.address.to_string()
    }

    /// Whether a connection made from now on is dropped as soon as it is accepted.
    pub(crate) fn refuse(&self, refusing: bool) {
        self.state.refusing.store(refusing, Ordering::SeqCst);
    }

    /// Whether a connection made from now on is forwarded until the server is ready for its first query, and
    /// from then on is held open and answered nothing.
    pub(crate) fn silence(&self, silencing: bool) {
        self.state.silencing.store(silencing, Ordering::SeqCst);
    }

    /// Whether a connection made from now on is accepted and then held, nothing read from it and nothing sent to
    /// the server, until [`Proxy::release`] lets it through: the node that made it is waiting for an answer.
    pub(crate) fn park(&self, parking: bool) {
        self.state.parking.store(parking, Ordering::SeqCst);
    }

    /// Lets `count` of the parked connections through, and the next ones to be parked, when there are fewer.
    pub(crate) fn release(&self, count: usize) {
        self.state.gate.add_permits(count);
    }

    /// How many connections are parked now.
    pub(crate) fn parked(&self) -> usize {
        self.state.parked.load(Ordering::SeqCst)
    }

    /// Whether every connection through the proxy, those open now included, holds the bytes it is passed instead
    /// of forwarding them, and forwards them when it is unfrozen: a server that was answering and now says nothing.
    pub(crate) fn freeze(&self, frozen: bool) {
        self.state.frozen.send_replace(frozen);
    }

    /// Where the connections made from now on go.
    pub(crate) fn retarget(&self, upstream: &str) {
        upstream.clone_into(&mut locked(&self.state.upstream));
    }

    /// Closes every connection through the proxy now.
    pub(crate) fn cut(&self) {
        for forwarding in locked(&self.state.forwarding).drain(..) {
            forwarding.abort();
        }
    }

    /// How many connections the proxy has accepted, those it refused included.
    pub(crate) fn accepted(&self) -> usize {
        self.state.accepted.load(Ordering::SeqCst)
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.accepting.abort();
        self.cut();
    }
}

async fn accept(listener: TcpListener, state: Arc<State>) {
    loop {
        let Ok((client, _from)) = listener.accept().await else {
            return;
        };
        let refusing = state.refusing.load(Ordering::SeqCst);
        let silencing = state.silencing.load(Ordering::SeqCst);
        let parking = state.parking.load(Ordering::SeqCst);
        state.accepted.fetch_add(1, Ordering::SeqCst);
        if refusing {
            continue;
        }
        let upstream = locked(&state.upstream).clone();
        let forwarding = if parking {
            tokio::spawn(parked_then_forwarded(client, upstream, Arc::clone(&state)))
        } else if silencing {
            tokio::spawn(forward_until_ready(client, upstream))
        } else {
            tokio::spawn(forward(client, upstream, state.frozen.subscribe()))
        };
        locked(&state.forwarding).push(forwarding.abort_handle());
    }
}

/// Counts the connection as parked for as long as the task lives, a task that is aborted included.
struct Parked<'a>(&'a AtomicUsize);

impl<'a> Parked<'a> {
    fn count(counter: &'a AtomicUsize) -> Self {
        counter.fetch_add(1, Ordering::SeqCst);
        Self(counter)
    }
}

impl Drop for Parked<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Holds `client` until [`Proxy::release`] lets it through, and forwards it from then on.
async fn parked_then_forwarded(client: TcpStream, upstream: String, state: Arc<State>) {
    {
        let _parked = Parked::count(&state.parked);
        match state.gate.acquire().await {
            Ok(permit) => permit.forget(),
            Err(_closed) => return,
        }
    }
    forward(client, upstream, state.frozen.subscribe()).await;
}

async fn forward(mut client: TcpStream, upstream: String, frozen: watch::Receiver<bool>) {
    let Ok(mut server) = TcpStream::connect(upstream).await else {
        return;
    };
    let (from_client, to_client) = client.split();
    let (from_server, to_server) = server.split();
    tokio::select! {
        () = pass(from_client, to_server, frozen.clone()) => {}
        () = pass(from_server, to_client, frozen) => {}
    }
}

/// Passes what `from` sends on to `to` until either ends, holding each chunk for as long as the proxy is frozen.
async fn pass(
    mut from: impl AsyncRead + Unpin,
    mut to: impl AsyncWrite + Unpin,
    mut frozen: watch::Receiver<bool>,
) {
    let mut chunk = vec![0_u8; 8192];
    loop {
        let Ok(count @ 1..) = from.read(&mut chunk).await else {
            return;
        };
        let Some(bytes) = chunk.get(..count) else {
            return;
        };
        if frozen.wait_for(|frozen| !*frozen).await.is_err() {
            return;
        }
        if to.write_all(bytes).await.is_err() {
            return;
        }
    }
}

/// The type byte of the message with which a server says it is ready for a query.
const READY_FOR_QUERY: u8 = b'Z';

/// Forwards both ways until the server has sent `ReadyForQuery`, then keeps the connection open and passes nothing
/// on in either direction: the client is connected and authenticated, and every command it sends goes unanswered.
async fn forward_until_ready(mut client: TcpStream, upstream: String) {
    let Ok(mut server) = TcpStream::connect(upstream).await else {
        return;
    };
    let mut ready = false;
    let mut unread = Vec::new();
    let mut from_server = vec![0_u8; 8192];
    let mut from_client = vec![0_u8; 8192];
    loop {
        tokio::select! {
            read = server.read(&mut from_server), if !ready => {
                let Ok(count @ 1..) = read else { return };
                let Some(chunk) = from_server.get(..count) else { return };
                ready = holds_ready_for_query(&mut unread, chunk);
                if client.write_all(chunk).await.is_err() {
                    return;
                }
            }
            read = client.read(&mut from_client) => {
                let Ok(count @ 1..) = read else { return };
                let Some(chunk) = from_client.get(..count) else { return };
                if !ready && server.write_all(chunk).await.is_err() {
                    return;
                }
            }
        }
    }
}

/// Adds `chunk` to the bytes of the server's messages read so far, and whether a whole `ReadyForQuery` is among
/// them.
fn holds_ready_for_query(unread: &mut Vec<u8>, chunk: &[u8]) -> bool {
    unread.extend_from_slice(chunk);
    let mut ready = false;
    while let [kind, a, b, c, d, ..] = unread.as_slice() {
        let length = usize::try_from(u32::from_be_bytes([*a, *b, *c, *d])).unwrap_or(usize::MAX);
        let message = length.saturating_add(1);
        if unread.len() < message {
            break;
        }
        ready |= *kind == READY_FOR_QUERY;
        unread.drain(..message);
    }
    ready
}
