//! A forwarder between a node and a server that counts the messages the node sends, by their type byte, so that
//! a test states what a Backend call costs on the wire: how many simple queries, how many extended-protocol
//! syncs, how many statements parsed. The messages of a call are all counted before the answer of the call
//! returns, since the server answers only what it was sent.

use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

const SIMPLE_QUERY: u8 = b'Q';
const SYNC: u8 = b'S';
const PARSE: u8 = b'P';

#[derive(Default)]
struct Counts {
    by_type: Vec<AtomicUsize>,
}

pub(crate) struct Tap {
    address: SocketAddr,
    counts: Arc<Counts>,
    accepting: JoinHandle<()>,
}

/// What the node had sent when it was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Sent {
    pub(crate) simple_queries: usize,
    pub(crate) syncs: usize,
    pub(crate) parses: usize,
}

impl Sent {
    /// What was sent after `earlier` was read.
    pub(crate) fn since(self, earlier: Self) -> Self {
        Self {
            simple_queries: self.simple_queries - earlier.simple_queries,
            syncs: self.syncs - earlier.syncs,
            parses: self.parses - earlier.parses,
        }
    }
}

impl Tap {
    /// A forwarder to `upstream` (`host:port`) on a free port of the loopback address.
    pub(crate) async fn start(upstream: &str) -> io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let counts = Arc::new(Counts {
            by_type: (0..=u8::MAX).map(|_| AtomicUsize::new(0)).collect(),
        });
        let accepting = tokio::spawn(accept(listener, upstream.to_owned(), Arc::clone(&counts)));
        Ok(Self {
            address,
            counts,
            accepting,
        })
    }

    /// Where to connect to reach the tap, as `host:port`.
    pub(crate) fn address(&self) -> String {
        self.address.to_string()
    }

    pub(crate) fn sent(&self) -> Sent {
        Sent {
            simple_queries: self.counts.of(SIMPLE_QUERY),
            syncs: self.counts.of(SYNC),
            parses: self.counts.of(PARSE),
        }
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        self.accepting.abort();
    }
}

impl Counts {
    fn of(&self, kind: u8) -> usize {
        self.by_type
            .get(usize::from(kind))
            .map_or(0, |count| count.load(Ordering::SeqCst))
    }

    fn add(&self, kind: u8) {
        if let Some(count) = self.by_type.get(usize::from(kind)) {
            count.fetch_add(1, Ordering::SeqCst);
        }
    }
}

async fn accept(listener: TcpListener, upstream: String, counts: Arc<Counts>) {
    loop {
        let Ok((client, _from)) = listener.accept().await else {
            return;
        };
        tokio::spawn(forward(client, upstream.clone(), Arc::clone(&counts)));
    }
}

async fn forward(mut client: TcpStream, upstream: String, counts: Arc<Counts>) {
    let Ok(mut server) = TcpStream::connect(upstream).await else {
        return;
    };
    let (mut from_client, mut to_client) = client.split();
    let (mut from_server, mut to_server) = server.split();
    let to_the_server = async {
        let mut messages = Messages::default();
        let mut chunk = vec![0_u8; 16384];
        loop {
            let Ok(count @ 1..) = from_client.read(&mut chunk).await else {
                return;
            };
            let Some(bytes) = chunk.get(..count) else {
                return;
            };
            messages.read(bytes, &counts);
            if to_server.write_all(bytes).await.is_err() {
                return;
            }
        }
    };
    let to_the_client = async {
        let mut chunk = vec![0_u8; 16384];
        loop {
            let Ok(count @ 1..) = from_server.read(&mut chunk).await else {
                return;
            };
            let Some(bytes) = chunk.get(..count) else {
                return;
            };
            if to_client.write_all(bytes).await.is_err() {
                return;
            }
        }
    };
    tokio::select! {
        () = to_the_server => {}
        () = to_the_client => {}
    }
}

/// The messages a client sends: the first has no type byte, every later one has a type byte and a length that
/// counts itself.
#[derive(Default)]
struct Messages {
    unread: Vec<u8>,
    started: bool,
}

impl Messages {
    fn read(&mut self, bytes: &[u8], counts: &Counts) {
        self.unread.extend_from_slice(bytes);
        loop {
            let (kind, length_at) = if self.started {
                match self.unread.first() {
                    Some(kind) => (Some(*kind), 1_usize),
                    None => return,
                }
            } else {
                (None, 0_usize)
            };
            let Some(&[a, b, c, d]) = self
                .unread
                .get(length_at..length_at.saturating_add(4))
                .and_then(|bytes| <&[u8; 4]>::try_from(bytes).ok())
            else {
                return;
            };
            let length = usize::try_from(u32::from_be_bytes([a, b, c, d])).unwrap_or(usize::MAX);
            let whole = length_at.saturating_add(length);
            if self.unread.len() < whole {
                return;
            }
            self.unread.drain(..whole);
            self.started = true;
            if let Some(kind) = kind {
                counts.add(kind);
            }
        }
    }
}
