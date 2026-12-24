//! A TCP forwarder between a node and a server that a test cuts, refuses, silences and points elsewhere, so that a
//! listen connection is lost, kept down, left answering nothing and sent to a place where `LISTEN` does not work at
//! the moments the test says.

use std::io;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::{AbortHandle, JoinHandle};

struct State {
    upstream: Mutex<String>,
    refusing: AtomicBool,
    silencing: AtomicBool,
    accepted: AtomicUsize,
    forwarding: Mutex<Vec<AbortHandle>>,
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
        state.accepted.fetch_add(1, Ordering::SeqCst);
        if refusing {
            continue;
        }
        let upstream = locked(&state.upstream).clone();
        let forwarding = if silencing {
            tokio::spawn(forward_until_ready(client, upstream))
        } else {
            tokio::spawn(forward(client, upstream))
        };
        locked(&state.forwarding).push(forwarding.abort_handle());
    }
}

async fn forward(mut client: TcpStream, upstream: String) {
    if let Ok(mut server) = TcpStream::connect(upstream).await {
        drop(copy_bidirectional(&mut client, &mut server).await);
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
