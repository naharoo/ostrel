//! A TCP forwarder between a node and a server that a test cuts, refuses and points elsewhere, so that a listen
//! connection is lost, kept down and sent to a place where `LISTEN` does not work at the moments the test says.

use std::io;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::io::copy_bidirectional;
use tokio::net::{TcpListener, TcpStream};
use tokio::task::{AbortHandle, JoinHandle};

struct State {
    upstream: Mutex<String>,
    refusing: AtomicBool,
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
        state.accepted.fetch_add(1, Ordering::SeqCst);
        if state.refusing.load(Ordering::SeqCst) {
            continue;
        }
        let upstream = locked(&state.upstream).clone();
        let forwarding = tokio::spawn(forward(client, upstream));
        locked(&state.forwarding).push(forwarding.abort_handle());
    }
}

async fn forward(mut client: TcpStream, upstream: String) {
    if let Ok(mut server) = TcpStream::connect(upstream).await {
        drop(copy_bidirectional(&mut client, &mut server).await);
    }
}
