use std::io::Write as _;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::Poll;
use std::time::Duration;

use axum::Router;
use axum::extract::ConnectInfo;
use axum::routing::get;
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio::sync::{Notify, oneshot};

use ostrel_backend::SystemClock;
use ostrel_core::open_count::OpenCount;

use super::*;
use crate::test_support::logging;

const PATIENCE: Duration = Duration::from_secs(20);

async fn on_loopback() -> (tokio::net::TcpListener, SocketAddr) {
    let taken = bound(&"127.0.0.1:0".parse().expect("an address"))
        .await
        .expect("a free port is taken");
    let address = taken.local_addr();
    (taken.listen().expect("the port listens"), address)
}

fn peer_router() -> Router {
    Router::new().route(
        "/peer",
        get(|ConnectInfo(peer): ConnectInfo<SocketAddr>| async move { peer.ip().to_string() }),
    )
}

/// Reads one answer from a connection kept open, and leaves it open.
async fn requested<S: AsyncRead + AsyncWrite + Unpin>(connection: &mut S) -> String {
    connection
        .write_all(b"GET /peer HTTP/1.1\r\nHost: node\r\n\r\n")
        .await
        .expect("the request is sent");
    let mut answer = vec![0_u8; 1024];
    let read = tokio::time::timeout(PATIENCE, connection.read(&mut answer))
        .await
        .expect("the node answers in time")
        .expect("the answer is read");
    String::from_utf8_lossy(&answer[..read]).into_owned()
}

#[tokio::test]
async fn a_port_that_is_bound_refuses_every_connection_until_it_listens() {
    let taken = bound(&"127.0.0.1:0".parse().expect("an address"))
        .await
        .expect("a free port is taken");
    let address = taken.local_addr();

    let refused = TcpStream::connect(address)
        .await
        .expect_err("a port that is bound and does not listen refuses");

    assert_eq!(refused.kind(), io::ErrorKind::ConnectionRefused);
}

#[tokio::test]
async fn a_port_that_listens_accepts_connections_into_its_backlog_before_it_is_served() {
    let (listener, address) = on_loopback().await;

    let connection = TcpStream::connect(address).await;

    assert!(connection.is_ok(), "a port that listens accepts");
    drop(listener);
}

#[tokio::test]
async fn an_address_bound_twice_fails_the_second_listen_naming_the_address() {
    let first = bound(&"127.0.0.1:0".parse().expect("an address"))
        .await
        .expect("a free port is taken");
    let address = first.local_addr();
    let second = bound(&address.to_string().parse().expect("an address"))
        .await
        .expect("an address nobody listens on is bound");
    let _listening = first.listen().expect("the first port listens");

    let failed = second.listen().expect_err("the second port cannot listen");

    assert_eq!(failed.address, address.to_string());
    assert_eq!(failed.source.kind(), io::ErrorKind::AddrInUse);
}

#[tokio::test]
async fn an_address_taken_by_another_listener_is_a_bind_that_failed_naming_it() {
    let (_taken, address) = on_loopback().await;
    let host_port = address.to_string().parse().expect("an address");

    let failed = bound(&host_port).await.err();

    let failed = failed.expect("the port is taken");
    assert_eq!(failed.address, address.to_string());
    assert_eq!(failed.source.kind(), io::ErrorKind::AddrInUse);
    assert_eq!(
        failed.to_string(),
        format!("cannot bind {address}: {}", failed.source)
    );
}

#[tokio::test]
async fn a_router_is_served_with_the_peer_address_attached() {
    let (listener, address) = on_loopback().await;
    let (stop, stopped) = oneshot::channel::<()>();
    let serving = tokio::spawn(serving(
        listener,
        Connections::new(),
        &SystemClock,
        peer_router(),
        CONTROL_AND_OPS_STREAM_LIMIT,
        async move {
            let _asked = stopped.await;
        },
    ));

    let mut connection = TcpStream::connect(address).await.expect("the node accepts");
    let answer = requested(&mut connection).await;

    assert!(
        answer.starts_with("HTTP/1.1 200 OK") && answer.ends_with("\r\n\r\n127.0.0.1"),
        "{answer:?} is a 200 that names the peer"
    );
    drop(connection);
    let _asked = stop.send(());
    tokio::time::timeout(PATIENCE, serving)
        .await
        .expect("serving ends once asked to stop")
        .expect("serving does not panic");
}

#[tokio::test]
async fn a_request_in_flight_when_serving_is_asked_to_stop_is_still_answered() {
    let (listener, address) = on_loopback().await;
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let router = Router::new().route(
        "/slow",
        get({
            let (started, release) = (Arc::clone(&started), Arc::clone(&release));
            move || async move {
                started.notify_one();
                release.notified().await;
                "late"
            }
        }),
    );
    let (stop, stopped) = oneshot::channel::<()>();
    let serving = tokio::spawn(serving(
        listener,
        Connections::new(),
        &SystemClock,
        router,
        CONTROL_AND_OPS_STREAM_LIMIT,
        async move {
            let _asked = stopped.await;
        },
    ));
    let mut connection = TcpStream::connect(address).await.expect("the node accepts");
    connection
        .write_all(b"GET /slow HTTP/1.1\r\nHost: node\r\nConnection: close\r\n\r\n")
        .await
        .expect("the request is sent");
    tokio::time::timeout(PATIENCE, started.notified())
        .await
        .expect("the handler started");

    let _asked = stop.send(());
    release.notify_one();

    let mut answer = String::new();
    tokio::time::timeout(PATIENCE, connection.read_to_string(&mut answer))
        .await
        .expect("the node answers in time")
        .expect("the answer is read");
    assert!(
        answer.starts_with("HTTP/1.1 200 OK") && answer.ends_with("late"),
        "{answer:?} is the answer the handler gave after the stop was asked"
    );
    tokio::time::timeout(PATIENCE, serving)
        .await
        .expect("serving ends once its last request is answered")
        .expect("serving does not panic");
}

/// What a request on a kept-alive HTTP/1.1 connection that arrives after the stop was asked meets: a request that
/// is already on the wire while the one before it is still answered is held open by the slow handler. The first
/// answer is released once serving has taken the stop, which on this runtime's one thread is after it began its
/// graceful shutdown, so the order does not depend on which task wakes first.
#[tokio::test]
async fn a_request_that_follows_one_in_flight_on_a_connection_when_the_stop_is_asked_never_reaches_the_router()
 {
    let (listener, address) = on_loopback().await;
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let reached = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let router = Router::new()
        .route(
            "/slow",
            get({
                let (started, release) = (Arc::clone(&started), Arc::clone(&release));
                move || async move {
                    started.notify_one();
                    release.notified().await;
                    "first"
                }
            }),
        )
        .route(
            "/later",
            get({
                let reached = Arc::clone(&reached);
                move || async move {
                    let _before = reached.fetch_add(1, Ordering::SeqCst);
                    "second"
                }
            }),
        );
    let (stop, stopped) = oneshot::channel::<()>();
    let stop_seen = Arc::new(Notify::new());
    let serving = tokio::spawn(serving(
        listener,
        Connections::new(),
        &SystemClock,
        router,
        CONTROL_AND_OPS_STREAM_LIMIT,
        {
            let stop_seen = Arc::clone(&stop_seen);
            async move {
                let _asked = stopped.await;
                stop_seen.notify_one();
            }
        },
    ));
    let mut connection = TcpStream::connect(address).await.expect("the node accepts");
    connection
        .write_all(b"GET /slow HTTP/1.1\r\nHost: node\r\n\r\n")
        .await
        .expect("the first request is sent");
    tokio::time::timeout(PATIENCE, started.notified())
        .await
        .expect("the first handler started");
    connection
        .write_all(b"GET /later HTTP/1.1\r\nHost: node\r\n\r\n")
        .await
        .expect("the second request is on the wire while the first is in flight");

    let _asked = stop.send(());
    tokio::time::timeout(PATIENCE, stop_seen.notified())
        .await
        .expect("serving saw the stop and began its graceful shutdown");
    release.notify_one();

    let mut answers = String::new();
    tokio::time::timeout(PATIENCE, connection.read_to_string(&mut answers))
        .await
        .expect("the node ends the connection after the answer in flight")
        .expect("the answers are read");
    assert!(
        answers.starts_with("HTTP/1.1 200 OK") && answers.ends_with("first"),
        "{answers:?} is the answer in flight"
    );
    assert!(
        answers.to_ascii_lowercase().contains("connection: close"),
        "{answers:?} says the connection ends with it"
    );
    assert_eq!(
        answers.matches("HTTP/1.1").count(),
        1,
        "{answers:?} holds the one answer"
    );
    tokio::time::timeout(PATIENCE, serving)
        .await
        .expect("serving ends once its connection is gone")
        .expect("serving does not panic");
    assert_eq!(
        reached.load(Ordering::SeqCst),
        0,
        "the request of the window reached no handler"
    );
}

/// A kept-alive connection with nothing in flight is closed as the stop is asked, so a request sent afterwards
/// meets a closed connection and no handler.
#[tokio::test]
async fn an_idle_kept_alive_connection_is_closed_when_the_stop_is_asked() {
    let (listener, address) = on_loopback().await;
    let (stop, serving) = serving_on(listener, &Connections::new(), peer_router());
    let mut connection = TcpStream::connect(address).await.expect("the node accepts");
    let answer = requested(&mut connection).await;
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");

    let _asked = stop.send(());

    let mut rest = Vec::new();
    let read = tokio::time::timeout(PATIENCE, connection.read_to_end(&mut rest))
        .await
        .expect("the node closes the idle connection")
        .expect("the end is read");
    assert_eq!(read, 0, "nothing more is sent: {rest:?}");
    tokio::time::timeout(PATIENCE, serving)
        .await
        .expect("serving ends")
        .expect("serving does not panic");
}

/// An event stream of two events, the second of which is sent when the application says so.
struct TwoEvents {
    sent_first: bool,
    done: bool,
    ends: Pin<Box<dyn Future<Output = ()> + Send>>,
}

impl hyper::body::Body for TwoEvents {
    type Data = bytes::Bytes;
    type Error = io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<hyper::body::Frame<bytes::Bytes>, io::Error>>> {
        if !self.sent_first {
            self.sent_first = true;
            return Poll::Ready(Some(Ok(hyper::body::Frame::data("first\n".into()))));
        }
        if self.done {
            return Poll::Ready(None);
        }
        match self.ends.as_mut().poll(cx) {
            Poll::Ready(()) => {
                self.done = true;
                Poll::Ready(Some(Ok(hyper::body::Frame::data("last\n".into()))))
            }
            Poll::Pending => Poll::Pending,
        }
    }
}

/// A body that outlives the stop is ended by the application and by nothing the port does: the port waits for
/// it, so a stream that watches no drain signal runs the node's drain to its timeout and is cut there.
#[tokio::test]
async fn an_event_stream_the_application_ends_after_the_stop_ends_the_port_without_a_cut() {
    let (listener, address) = on_loopback().await;
    let ends = Arc::new(Notify::new());
    let router = Router::new().route(
        "/events",
        get({
            let ends = Arc::clone(&ends);
            move || {
                let ends = Arc::clone(&ends);
                async move {
                    axum::body::Body::new(TwoEvents {
                        sent_first: false,
                        done: false,
                        ends: Box::pin(async move { ends.notified().await }),
                    })
                }
            }
        }),
    );
    let connections = Connections::new();
    let (stop, serving) = serving_on(listener, &connections, router);
    let mut client = TcpStream::connect(address).await.expect("the node accepts");
    client
        .write_all(b"GET /events HTTP/1.1\r\nHost: node\r\n\r\n")
        .await
        .expect("the request is sent");
    let mut seen = String::new();
    while !seen.contains("first") {
        let mut chunk = vec![0_u8; 1024];
        let read = tokio::time::timeout(PATIENCE, client.read(&mut chunk))
            .await
            .expect("the first event arrives")
            .expect("it is read");
        seen.push_str(&String::from_utf8_lossy(&chunk[..read]));
    }

    let _asked = stop.send(());
    ends.notify_one();

    tokio::time::timeout(PATIENCE, client.read_to_string(&mut seen))
        .await
        .expect("the stream ends once the application ends it")
        .expect("the rest is read");
    assert!(
        seen.contains("last"),
        "{seen:?} is the event sent after the stop was asked"
    );
    tokio::time::timeout(PATIENCE, serving)
        .await
        .expect("serving ends once its stream is over")
        .expect("serving does not panic");
    assert_eq!(connections.open(), 0);
    assert!(
        !*connections.shared.cut.borrow(),
        "the port ended without cutting a connection"
    );
}

#[tokio::test]
async fn a_connection_a_port_serves_is_counted_while_it_is_open_and_not_after_the_client_closes_it()
{
    let (listener, address) = on_loopback().await;
    let connections = Connections::new();
    let (stop, stopped) = oneshot::channel::<()>();
    let serving = tokio::spawn(serving(
        listener,
        connections.clone(),
        &SystemClock,
        peer_router(),
        CONTROL_AND_OPS_STREAM_LIMIT,
        async move {
            let _asked = stopped.await;
        },
    ));
    let mut connection = TcpStream::connect(address).await.expect("the node accepts");
    let _answer = requested(&mut connection).await;

    assert_eq!(connections.open(), 1);

    drop(connection);
    tokio::time::timeout(PATIENCE, connections.none_open())
        .await
        .expect("the connection is no longer counted once the client closed it");
    assert_eq!(connections.open(), 0);
    let _asked = stop.send(());
    tokio::time::timeout(PATIENCE, serving)
        .await
        .expect("serving ends once asked to stop")
        .expect("serving does not panic");
}

#[tokio::test]
async fn a_port_that_has_stopped_serving_refuses_new_connections() {
    let (listener, address) = on_loopback().await;
    let (stop, stopped) = oneshot::channel::<()>();
    let serving = tokio::spawn(serving(
        listener,
        Connections::new(),
        &SystemClock,
        peer_router(),
        CONTROL_AND_OPS_STREAM_LIMIT,
        async move {
            let _asked = stopped.await;
        },
    ));
    let _asked = stop.send(());
    tokio::time::timeout(PATIENCE, serving)
        .await
        .expect("serving ends once asked to stop")
        .expect("serving does not panic");

    let refused = TcpStream::connect(address)
        .await
        .expect_err("a port that stopped serving refuses");

    assert_eq!(refused.kind(), io::ErrorKind::ConnectionRefused);
}

/// On Linux two sockets that do not listen share an address, so a duplicate surfaces at listen.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_port_on_an_address_another_port_listens_on_fails_at_listen_saying_it_cannot_listen() {
    let first = bound(&"127.0.0.1:0".parse().expect("an address"))
        .await
        .expect("a free port is taken");
    let address = first.local_addr();
    let second = bound(&address.to_string().parse().expect("an address"))
        .await
        .expect("a socket that does not listen shares the address");
    let _listening = first.listen().expect("the first port listens");

    let refused = second.listen().expect_err("the address is listened on");

    assert_eq!(
        (
            refused
                .to_string()
                .starts_with(&format!("cannot listen on {address}: ")),
            refused.address.clone(),
            refused.source.kind()
        ),
        (true, address.to_string(), io::ErrorKind::AddrInUse),
        "{refused}"
    );
}

#[tokio::test]
async fn a_connection_a_port_accepts_sends_what_it_writes_at_once() {
    let (listener, address) = on_loopback().await;
    let mut counting = Counting {
        listener,
        connections: Connections::new(),
        clock: &SystemClock,
    };
    let _client = bounded_connect(address).await;

    let (accepted, _peer) = counting.accept().await;

    assert!(
        accepted
            .io
            .nodelay()
            .expect("the accepted socket answers its options"),
        "an accepted connection must not hold a small write back for an acknowledgement"
    );
}

async fn bounded_connect(address: SocketAddr) -> TcpStream {
    tokio::time::timeout(PATIENCE, TcpStream::connect(address))
        .await
        .expect("the connection opens")
        .expect("the port accepts")
}

#[tokio::test]
async fn connections_that_are_open_are_counted_until_they_are_dropped() {
    let connections = Connections::new();
    let (first, _first_peer) = tokio::io::duplex(64);
    let (second, _second_peer) = tokio::io::duplex(64);

    let first = connections.track(first);
    let second = connections.track(second);
    assert_eq!(connections.open(), 2);
    drop(first);
    assert_eq!(connections.open(), 1);
    drop(second);
    assert_eq!(connections.open(), 0);
}

#[tokio::test]
async fn cutting_ends_the_reads_of_every_open_connection_and_counts_them() {
    let connections = Connections::new();
    let (first, _first_peer) = tokio::io::duplex(64);
    let (second, _second_peer) = tokio::io::duplex(64);
    let mut first = connections.track(first);
    let mut second = connections.track(second);
    let reading = tokio::spawn(async move {
        let mut byte = [0_u8; 1];
        let read = first.read(&mut byte).await;
        (
            read.expect("a cut connection reads the end of the stream"),
            first,
        )
    });

    assert_eq!(connections.cut(), 2);

    let (read, _first) = tokio::time::timeout(PATIENCE, reading)
        .await
        .expect("a read that was waiting ends when the connection is cut")
        .expect("the reader does not panic");
    assert_eq!(read, 0);
    let mut byte = [0_u8; 1];
    let read = tokio::time::timeout(PATIENCE, second.read(&mut byte))
        .await
        .expect("a read of a cut connection ends");
    assert_eq!(
        read.expect("a cut connection reads the end of the stream"),
        0
    );
}

#[tokio::test]
async fn a_write_to_a_cut_connection_fails_as_a_broken_pipe() {
    let connections = Connections::new();
    let (held, _peer) = tokio::io::duplex(64);
    let mut held = connections.track(held);

    assert_eq!(connections.cut(), 1);

    let failed = held
        .write_all(b"late")
        .await
        .expect_err("the connection is cut");
    assert_eq!(failed.kind(), io::ErrorKind::BrokenPipe);
}

#[tokio::test]
async fn cutting_with_nothing_open_cuts_nothing() {
    assert_eq!(Connections::new().cut(), 0);
}

#[tokio::test]
async fn a_connection_that_closed_before_the_cut_is_not_counted_in_it() {
    let connections = Connections::new();
    let (closed, _closed_peer) = tokio::io::duplex(64);
    let (open, _open_peer) = tokio::io::duplex(64);
    let closed = connections.track(closed);
    let _open = connections.track(open);
    drop(closed);

    assert_eq!(connections.cut(), 1);
}

#[tokio::test]
async fn a_connection_that_arrives_after_the_cut_is_cut_at_once() {
    let connections = Connections::new();
    assert_eq!(connections.cut(), 0);
    let (late, _peer) = tokio::io::duplex(64);
    let mut late = connections.track(late);

    let mut byte = [0_u8; 1];
    let read = tokio::time::timeout(PATIENCE, late.read(&mut byte))
        .await
        .expect("a read of a cut connection ends");
    assert_eq!(read.expect("a cut connection reads the end"), 0);
}

#[tokio::test]
async fn a_request_that_never_answers_ends_with_the_cut_and_serving_returns() {
    let (listener, address) = on_loopback().await;
    let connections = Connections::new();
    let (started, has_started) = oneshot::channel::<()>();
    let started = Arc::new(Mutex::new(Some(started)));
    let router = Router::new().route(
        "/never",
        get(move || {
            let started = Arc::clone(&started);
            async move {
                let sender = started
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .take();
                if let Some(sender) = sender {
                    let _sent = sender.send(());
                }
                std::future::pending::<&str>().await
            }
        }),
    );
    let (stop, stopped) = oneshot::channel::<()>();
    let serving = tokio::spawn(serving(
        listener,
        connections.clone(),
        &SystemClock,
        router,
        CONTROL_AND_OPS_STREAM_LIMIT,
        async move {
            let _asked = stopped.await;
        },
    ));
    let mut connection = TcpStream::connect(address).await.expect("the node accepts");
    connection
        .write_all(b"GET /never HTTP/1.1\r\nHost: node\r\n\r\n")
        .await
        .expect("the request is sent");
    tokio::time::timeout(PATIENCE, has_started)
        .await
        .expect("the handler started")
        .expect("the handler reports");
    let _asked = stop.send(());

    assert_eq!(connections.cut(), 1);

    let mut answer = Vec::new();
    let read = tokio::time::timeout(PATIENCE, connection.read_to_end(&mut answer))
        .await
        .expect("the cut ends the connection the client holds");
    assert_eq!(
        read.expect("the connection ends with the end of the stream, not a reset"),
        0
    );
    assert_eq!(answer, Vec::<u8>::new(), "the client saw no answer");
    tokio::time::timeout(PATIENCE, serving)
        .await
        .expect("serving returns once its connection is cut")
        .expect("serving does not panic");
}

#[tokio::test]
async fn a_cut_connection_stays_cut_for_every_later_read_write_and_flush() {
    let connections = Connections::new();
    let (held, _peer) = tokio::io::duplex(64);
    let mut held = connections.track(held);
    assert_eq!(connections.cut(), 1);
    let mut byte = [0_u8; 1];

    let first = held.read(&mut byte).await.expect("a cut read ends");
    let second = held.read(&mut byte).await.expect("a cut read ends again");
    let written = held
        .write_all(b"late")
        .await
        .expect_err("a cut write fails");
    let flushed = held.flush().await.expect_err("a cut flush fails");

    assert_eq!(
        (first, second, written.kind(), flushed.kind()),
        (0, 0, io::ErrorKind::BrokenPipe, io::ErrorKind::BrokenPipe)
    );
}

#[tokio::test]
async fn a_flush_of_a_connection_that_is_not_cut_reaches_the_connection() {
    let connections = Connections::new();
    let (held, _peer) = tokio::io::duplex(64);
    let mut held = connections.track(held);

    held.write_all(b"early")
        .await
        .expect("an open write succeeds");
    held.flush().await.expect("an open flush succeeds");
}

#[tokio::test]
async fn a_cut_connection_can_still_be_shut_down_so_the_peer_sees_the_end() {
    let connections = Connections::new();
    let (held, mut peer) = tokio::io::duplex(64);
    let mut held = connections.track(held);
    assert_eq!(connections.cut(), 1);

    held.shutdown().await.expect("a cut connection shuts down");

    let mut byte = [0_u8; 1];
    let read = tokio::time::timeout(PATIENCE, peer.read(&mut byte))
        .await
        .expect("the peer sees the end of the stream");
    assert_eq!(read.expect("the end is read"), 0);
}

#[tokio::test]
async fn none_open_resolves_when_the_last_tracked_connection_is_dropped() {
    let connections = Connections::new();
    let (first, _first_peer) = tokio::io::duplex(64);
    let (second, _second_peer) = tokio::io::duplex(64);
    let first = connections.track(first);
    let second = connections.track(second);
    let mut none_open = std::pin::pin!(connections.none_open());
    let pending = std::future::poll_fn(|cx| Poll::Ready(none_open.as_mut().poll(cx).is_pending()));

    assert!(pending.await, "two connections are open");
    drop(first);
    assert!(
        std::future::poll_fn(|cx| Poll::Ready(none_open.as_mut().poll(cx).is_pending())).await,
        "one connection is open"
    );
    drop(second);
    tokio::time::timeout(PATIENCE, none_open)
        .await
        .expect("none is open once the last connection is dropped");
}

#[tokio::test]
async fn none_open_resolves_at_once_when_nothing_is_tracked() {
    tokio::time::timeout(PATIENCE, Connections::new().none_open())
        .await
        .expect("nothing is open");
}

/// A writer that says which of its write methods were used and that it prefers vectored writes.
#[derive(Default)]
struct Vectored {
    plain_writes: usize,
    vectored_writes: usize,
}

impl AsyncWrite for Vectored {
    fn poll_write(
        mut self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.plain_writes += 1;
        Poll::Ready(Ok(buf.len()))
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        self.vectored_writes += 1;
        Poll::Ready(Ok(bufs.iter().map(|buf| buf.len()).sum()))
    }

    fn is_write_vectored(&self) -> bool {
        true
    }

    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

#[tokio::test]
async fn a_tracked_connection_is_as_vectored_as_the_connection_it_wraps() {
    let connections = Connections::new();
    let mut held = connections.track(Vectored::default());
    let slices = [io::IoSlice::new(b"one"), io::IoSlice::new(b"two")];

    let written = held
        .write_vectored(&slices)
        .await
        .expect("an open write succeeds");

    assert_eq!(
        (
            held.is_write_vectored(),
            written,
            held.io.vectored_writes,
            held.io.plain_writes
        ),
        (true, 6, 1, 0)
    );
}

#[tokio::test]
async fn a_vectored_write_to_a_cut_connection_fails_as_a_broken_pipe_and_reaches_nothing() {
    let connections = Connections::new();
    let mut held = connections.track(Vectored::default());
    assert_eq!(connections.cut(), 1);
    let slices = [io::IoSlice::new(b"one"), io::IoSlice::new(b"two")];

    let failed = held
        .write_vectored(&slices)
        .await
        .expect_err("the connection is cut");

    assert_eq!(
        (failed.kind(), held.io.vectored_writes, held.io.plain_writes),
        (io::ErrorKind::BrokenPipe, 0, 0)
    );
}

#[tokio::test]
async fn a_write_blocked_on_a_peer_that_does_not_read_is_woken_and_failed_by_the_cut() {
    let connections = Connections::new();
    let (held, _peer_that_never_reads) = tokio::io::duplex(8);
    let mut held = connections.track(held);
    let (blocked, is_blocked) = oneshot::channel::<()>();
    let mut blocked = Some(blocked);
    let mut write = Box::pin(async move { held.write_all(&[0_u8; 64]).await });
    let writing = tokio::spawn(std::future::poll_fn(move |cx| {
        let polled = write.as_mut().poll(cx);
        if polled.is_pending()
            && let Some(blocked) = blocked.take()
        {
            let _told = blocked.send(());
        }
        polled
    }));
    tokio::time::timeout(PATIENCE, is_blocked)
        .await
        .expect("the write blocked on the full buffer")
        .expect("the writer reports");

    assert_eq!(connections.cut(), 1);

    let failed = tokio::time::timeout(PATIENCE, writing)
        .await
        .expect("the cut woke the blocked write")
        .expect("the writer does not panic")
        .expect_err("the blocked write failed");
    assert_eq!(failed.kind(), io::ErrorKind::BrokenPipe);
}

const H2_PREFACE: &[u8] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";
const FRAME_HEADERS: u8 = 0x1;
const FRAME_SETTINGS: u8 = 0x4;
const FRAME_PING: u8 = 0x6;
const FLAG_ACK: u8 = 0x1;
const FLAG_END_HEADERS: u8 = 0x4;

fn h2_frame(kind: u8, flags: u8, stream: u32, payload: &[u8]) -> Vec<u8> {
    let length = u32::try_from(payload.len())
        .expect("a small payload")
        .to_be_bytes();
    let mut bytes = vec![length[1], length[2], length[3], kind, flags];
    bytes.extend_from_slice(&stream.to_be_bytes());
    bytes.extend_from_slice(payload);
    bytes
}

async fn next_h2_frame(connection: &mut TcpStream) -> io::Result<(u8, u8)> {
    let mut header = [0_u8; 9];
    connection.read_exact(&mut header).await?;
    let length = u32::from_be_bytes([0, header[0], header[1], header[2]]);
    let mut payload = vec![0_u8; usize::try_from(length).unwrap_or(usize::MAX)];
    connection.read_exact(&mut payload).await?;
    Ok((header[3], header[4]))
}

#[tokio::test]
async fn an_http2_client_that_never_answers_the_shutdown_ping_is_ended_by_the_cut() {
    let (listener, address) = on_loopback().await;
    let connections = Connections::new();
    let (started, has_started) = oneshot::channel::<()>();
    let started = Arc::new(Mutex::new(Some(started)));
    let router = Router::new().route(
        "/",
        axum::routing::any(move || {
            let started = Arc::clone(&started);
            async move {
                let sender = started
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .take();
                if let Some(sender) = sender {
                    let _sent = sender.send(());
                }
                std::future::pending::<&str>().await
            }
        }),
    );
    let (stop, stopped) = oneshot::channel::<()>();
    let serving = tokio::spawn(serving(
        listener,
        connections.clone(),
        &SystemClock,
        router,
        CONTROL_AND_OPS_STREAM_LIMIT,
        async move {
            let _asked = stopped.await;
        },
    ));
    let mut client = TcpStream::connect(address).await.expect("the node accepts");
    let headers = [&[0x83_u8, 0x86, 0x84, 0x01, 0x04][..], b"node"].concat();
    for bytes in [
        H2_PREFACE.to_vec(),
        h2_frame(FRAME_SETTINGS, 0, 0, &[]),
        h2_frame(FRAME_HEADERS, FLAG_END_HEADERS, 1, &headers),
    ] {
        client.write_all(&bytes).await.expect("the client sends");
    }
    tokio::time::timeout(PATIENCE, has_started)
        .await
        .expect("the handler started")
        .expect("the handler reports");
    let _asked = stop.send(());
    tokio::time::timeout(PATIENCE, async {
        loop {
            let (kind, flags) = next_h2_frame(&mut client)
                .await
                .expect("the node asks for the ping before it ends the connection");
            if kind == FRAME_PING && flags & FLAG_ACK == 0 {
                break;
            }
        }
    })
    .await
    .expect("the node sends the shutdown ping");

    assert_eq!(connections.cut(), 1);

    tokio::time::timeout(PATIENCE, async {
        while next_h2_frame(&mut client).await.is_ok() {}
    })
    .await
    .expect("the cut ends the connection of a client that never answers the ping");
    tokio::time::timeout(PATIENCE, serving)
        .await
        .expect("serving returns once its connection is cut")
        .expect("serving does not panic");
}

const FRAME_DATA: u8 = 0x0;
const FRAME_RST_STREAM: u8 = 0x3;
const FLAG_END_STREAM: u8 = 0x1;
const SETTING_MAX_CONCURRENT_STREAMS: u16 = 0x3;
const REFUSED_STREAM: u32 = 0x7;

struct H2Frame {
    kind: u8,
    flags: u8,
    stream: u32,
    payload: Vec<u8>,
}

/// A client that speaks HTTP/2 frame by frame, so that what the node sends is read exactly.
struct H2Client {
    connection: TcpStream,
}

impl H2Client {
    /// Opens a connection and completes the settings exchange; answers the client and the stream limit the
    /// node advertised, if it advertised one.
    async fn connect(address: SocketAddr) -> (Self, Option<u32>) {
        let mut client = Self {
            connection: bounded_connect(address).await,
        };
        client.send(H2_PREFACE.to_vec()).await;
        client.send(h2_frame(FRAME_SETTINGS, 0, 0, &[])).await;
        let settings = client
            .until("the settings of the node", |frame| {
                frame.kind == FRAME_SETTINGS && frame.flags & FLAG_ACK == 0
            })
            .await;
        client
            .send(h2_frame(FRAME_SETTINGS, FLAG_ACK, 0, &[]))
            .await;
        let (pairs, _rest) = settings.payload.as_chunks::<6>();
        let advertised = pairs.iter().find_map(|&[id_high, id_low, v0, v1, v2, v3]| {
            (u16::from_be_bytes([id_high, id_low]) == SETTING_MAX_CONCURRENT_STREAMS)
                .then(|| u32::from_be_bytes([v0, v1, v2, v3]))
        });
        (client, advertised)
    }

    async fn send(&mut self, bytes: Vec<u8>) {
        self.connection
            .write_all(&bytes)
            .await
            .expect("the client sends");
    }

    /// Opens `stream` with a complete request, so that the stream stays open until the node has answered.
    async fn open(&mut self, stream: u32) {
        let headers = [&[0x83_u8, 0x86, 0x84, 0x01, 0x04][..], b"node"].concat();
        self.send(h2_frame(
            FRAME_HEADERS,
            FLAG_END_HEADERS | FLAG_END_STREAM,
            stream,
            &headers,
        ))
        .await;
    }

    async fn until(&mut self, what: &str, found: impl Fn(&H2Frame) -> bool) -> H2Frame {
        let connection = &mut self.connection;
        tokio::time::timeout(PATIENCE, async {
            loop {
                let mut header = [0_u8; 9];
                connection
                    .read_exact(&mut header)
                    .await
                    .unwrap_or_else(|error| panic!("the node ended the connection: {error}"));
                let length = u32::from_be_bytes([0, header[0], header[1], header[2]]);
                let mut payload = vec![0_u8; usize::try_from(length).expect("a frame length")];
                connection
                    .read_exact(&mut payload)
                    .await
                    .expect("a payload");
                let frame = H2Frame {
                    kind: header[3],
                    flags: header[4],
                    stream: u32::from_be_bytes([header[5], header[6], header[7], header[8]]),
                    payload,
                };
                if found(&frame) {
                    return frame;
                }
            }
        })
        .await
        .unwrap_or_else(|_elapsed| panic!("the node never sent {what}"))
    }
}

/// A node serving every request by announcing it and then waiting for a permit from the test.
struct Held {
    opened: tokio::sync::mpsc::UnboundedReceiver<()>,
    release: Arc<Semaphore>,
}

impl Held {
    async fn opened(&mut self, count: usize) {
        for _ in 0..count {
            tokio::time::timeout(PATIENCE, self.opened.recv())
                .await
                .expect("a request reached its handler")
                .expect("the handler reports");
        }
    }
}

struct Limited {
    address: SocketAddr,
    held: Held,
    stop: oneshot::Sender<()>,
    serving: tokio::task::JoinHandle<()>,
}

impl Limited {
    async fn serving(max_concurrent_streams: u32) -> Self {
        let (listener, address) = on_loopback().await;
        let (announce, opened) = tokio::sync::mpsc::unbounded_channel();
        let release = Arc::new(Semaphore::new(0));
        let router = Router::new().route(
            "/",
            axum::routing::any({
                let release = Arc::clone(&release);
                move || {
                    let announce = announce.clone();
                    let release = Arc::clone(&release);
                    async move {
                        let _told = announce.send(());
                        release
                            .acquire()
                            .await
                            .expect("the gate stays open")
                            .forget();
                        "done"
                    }
                }
            }),
        );
        let (stop, stopped) = oneshot::channel::<()>();
        let serving = tokio::spawn(serving(
            listener,
            Connections::new(),
            &SystemClock,
            router,
            max_concurrent_streams,
            async move {
                let _asked = stopped.await;
            },
        ));
        Self {
            address,
            held: Held { opened, release },
            stop,
            serving,
        }
    }

    /// Lets every handler finish and stops serving; the clients must be dropped first.
    async fn finish(self) {
        self.held.release.add_permits(1_000);
        let _asked = self.stop.send(());
        tokio::time::timeout(PATIENCE, self.serving)
            .await
            .expect("serving ends once its clients are gone")
            .expect("serving does not panic");
    }
}

#[tokio::test]
async fn a_port_advertises_the_stream_limit_it_was_given() {
    let node = Limited::serving(3).await;

    let (client, advertised) = H2Client::connect(node.address).await;

    assert_eq!(advertised, Some(3));
    drop(client);
    node.finish().await;
}

#[tokio::test]
async fn each_port_advertises_its_own_stream_limit() {
    let first = Limited::serving(2).await;
    let second = Limited::serving(5).await;

    let (first_client, first_advertised) = H2Client::connect(first.address).await;
    let (second_client, second_advertised) = H2Client::connect(second.address).await;

    assert_eq!((first_advertised, second_advertised), (Some(2), Some(5)));
    drop((first_client, second_client));
    first.finish().await;
    second.finish().await;
}

/// Opens `limit` streams, each observed at its handler, then one more.
async fn refuses_the_stream_past(limit: u32) {
    let mut node = Limited::serving(limit).await;
    let (mut client, _advertised) = H2Client::connect(node.address).await;
    for index in 0..limit {
        client.open(1 + 2 * index).await;
    }
    node.held
        .opened(usize::try_from(limit).expect("a small limit"))
        .await;
    let past = 1 + 2 * limit;

    client.open(past).await;

    let refusal = client
        .until("a reset of the stream past the limit", |frame| {
            frame.kind == FRAME_RST_STREAM && frame.stream == past
        })
        .await;
    assert_eq!(
        refusal.payload,
        REFUSED_STREAM.to_be_bytes().to_vec(),
        "the stream past the limit is refused, not failed"
    );
    assert!(
        node.held.opened.try_recv().is_err(),
        "the refused stream reached no handler"
    );
    drop(client);
    node.finish().await;
}

#[tokio::test]
async fn the_stream_past_a_limit_of_one_is_refused_before_it_reaches_a_handler() {
    refuses_the_stream_past(1).await;
}

#[tokio::test]
async fn the_stream_past_a_limit_of_three_is_refused_before_it_reaches_a_handler() {
    refuses_the_stream_past(3).await;
}

#[tokio::test]
async fn a_stream_is_served_once_one_of_the_streams_held_open_has_ended() {
    let mut node = Limited::serving(2).await;
    let (mut client, _advertised) = H2Client::connect(node.address).await;
    client.open(1).await;
    client.open(3).await;
    node.held.opened(2).await;
    client.open(5).await;
    let _refused = client
        .until("a reset of the stream past the limit", |frame| {
            frame.kind == FRAME_RST_STREAM && frame.stream == 5
        })
        .await;

    node.held.release.add_permits(1);
    let _ended = client
        .until("the end of one of the streams held open", |frame| {
            frame.kind == FRAME_DATA
                && frame.flags & FLAG_END_STREAM != 0
                && (frame.stream == 1 || frame.stream == 3)
        })
        .await;
    client.open(7).await;

    node.held.opened(1).await;
    drop(client);
    node.finish().await;
}

#[tokio::test]
async fn a_second_connection_has_a_limit_of_its_own() {
    let mut node = Limited::serving(2).await;
    let (mut first, _advertised) = H2Client::connect(node.address).await;
    first.open(1).await;
    first.open(3).await;
    node.held.opened(2).await;
    let (mut second, _advertised) = H2Client::connect(node.address).await;

    second.open(1).await;
    second.open(3).await;
    node.held.opened(2).await;
    second.open(5).await;

    let refusal = second
        .until("a reset of the stream past the limit", |frame| {
            frame.kind == FRAME_RST_STREAM && frame.stream == 5
        })
        .await;
    assert_eq!(refusal.payload, REFUSED_STREAM.to_be_bytes().to_vec());
    drop((first, second));
    node.finish().await;
}

async fn ends(serving: tokio::task::JoinHandle<()>) {
    tokio::time::timeout(PATIENCE, serving)
        .await
        .expect("serving ends")
        .expect("serving does not panic");
}

#[test]
fn only_the_errors_that_belong_to_one_connection_are_skipped_without_a_wait() {
    for (kind, of_one_connection) in [
        (io::ErrorKind::ConnectionRefused, true),
        (io::ErrorKind::ConnectionAborted, true),
        (io::ErrorKind::ConnectionReset, true),
        (io::ErrorKind::BrokenPipe, false),
        (io::ErrorKind::NotConnected, false),
        (io::ErrorKind::TimedOut, false),
        (io::ErrorKind::Interrupted, false),
        (io::ErrorKind::WouldBlock, false),
        (io::ErrorKind::PermissionDenied, false),
        (io::ErrorKind::OutOfMemory, false),
        (io::ErrorKind::Other, false),
    ] {
        assert_eq!(
            is_of_one_connection(&io::Error::from(kind)),
            of_one_connection,
            "{kind:?}"
        );
    }
}

async fn until_open(connections: &Connections, count: usize) {
    let mut open = connections.shared.open.subscribe();
    tokio::time::timeout(PATIENCE, open.wait_for(|open| *open == count))
        .await
        .unwrap_or_else(|_elapsed| panic!("{count} connections never counted as open"))
        .expect("the count is kept");
}

#[tokio::test]
async fn a_connection_whose_handshake_fails_is_counted_while_it_is_open_and_not_after() {
    let (listener, address) = on_loopback().await;
    let connections = Connections::new();
    let (stop, serving) = serving_on(listener, &connections, peer_router());
    let mut client = bounded_connect(address).await;
    until_open(&connections, 1).await;

    client
        .write_all(b"\x00\x01 this is no http\r\n\r\n")
        .await
        .expect("the bytes are sent");

    let mut answer = Vec::new();
    tokio::time::timeout(PATIENCE, client.read_to_end(&mut answer))
        .await
        .expect("the node ends the connection")
        .expect("the answer is read");
    tokio::time::timeout(PATIENCE, connections.none_open())
        .await
        .expect("the connection that failed is no longer counted");
    assert_eq!(connections.open(), 0);
    let _asked = stop.send(());
    ends(serving).await;
}

async fn panicking() -> &'static str {
    panic!("a handler that panics")
}

#[tokio::test]
async fn a_connection_whose_handler_panics_is_counted_while_it_is_open_and_not_after() {
    let (listener, address) = on_loopback().await;
    let connections = Connections::new();
    let router = Router::new().route("/panics", get(panicking));
    let (stop, serving) = serving_on(listener, &connections, router);
    let mut client = bounded_connect(address).await;
    until_open(&connections, 1).await;

    client
        .write_all(b"GET /panics HTTP/1.1\r\nHost: node\r\n\r\n")
        .await
        .expect("the request is sent");

    let mut answer = Vec::new();
    tokio::time::timeout(PATIENCE, client.read_to_end(&mut answer))
        .await
        .expect("the node ends the connection")
        .expect("the answer is read");
    tokio::time::timeout(PATIENCE, connections.none_open())
        .await
        .expect("the connection whose handler panicked is no longer counted");
    assert_eq!(connections.open(), 0);
    let _asked = stop.send(());
    ends(serving).await;
}

#[tokio::test]
async fn a_connection_that_is_open_when_the_stop_is_asked_does_not_hold_the_port_open() {
    let (listener, address) = on_loopback().await;
    let connections = Connections::new();
    let (stop, serving) = serving_on(listener, &connections, peer_router());
    let mut client = bounded_connect(address).await;
    until_open(&connections, 1).await;

    let _asked = stop.send(());

    ends(serving).await;
    let mut rest = Vec::new();
    tokio::time::timeout(PATIENCE, client.read_to_end(&mut rest))
        .await
        .expect("the node closes the idle connection")
        .expect("the end of the connection is read");
    tokio::time::timeout(PATIENCE, connections.none_open())
        .await
        .expect("the connection that was open at the stop is no longer counted");
    assert_eq!(connections.open(), 0);
}

/// A listener on a socket that is bound and never listens, whose every `accept` fails with `EINVAL`.
fn failing_to_accept() -> tokio::net::TcpListener {
    let socket = bind_socket("127.0.0.1:0".parse().expect("an address"))
        .expect("a free port is taken")
        .0;
    let listener = std::net::TcpListener::from(
        std::os::fd::AsFd::as_fd(&socket)
            .try_clone_to_owned()
            .expect("the socket's descriptor is duplicated"),
    );
    listener
        .set_nonblocking(true)
        .expect("the test's own listener");
    tokio::net::TcpListener::from_std(listener).expect("the test's own listener")
}

fn serving_on(
    listener: tokio::net::TcpListener,
    connections: &Connections,
    router: Router,
) -> (oneshot::Sender<()>, tokio::task::JoinHandle<()>) {
    let (stop, stopped) = oneshot::channel::<()>();
    let serving = tokio::spawn(serving(
        listener,
        connections.clone(),
        &SystemClock,
        router,
        CONTROL_AND_OPS_STREAM_LIMIT,
        async move {
            let _asked = stopped.await;
        },
    ));
    (stop, serving)
}

#[tokio::test(start_paused = true)]
async fn a_port_whose_accept_fails_logs_it_and_waits_one_retry_before_it_tries_again() {
    let (logs, _guard) = logging();
    let began = tokio::time::Instant::now();
    let (stop, serving) = serving_on(failing_to_accept(), &Connections::new(), peer_router());

    tokio::time::sleep(ACCEPT_RETRY * 5 / 2).await;

    let text = logs.text();
    assert_eq!(
        text.matches("a port of this node could not accept a connection")
            .count(),
        3,
        "one failure at the start, and one after each retry: {text}"
    );
    let _asked = stop.send(());
    ends(serving).await;
    assert_eq!(
        began.elapsed(),
        ACCEPT_RETRY * 5 / 2,
        "a stop during the wait ends the port without waiting it out"
    );
}

mod nagle {
    use super::{logging, warn_if_nagle_stays_on};
    use std::io;
    use std::net::SocketAddr;

    fn peer() -> SocketAddr {
        "192.0.2.7:4433".parse().expect("an address")
    }

    #[test]
    fn a_connection_that_kept_nagles_algorithm_on_is_logged_at_warn_with_its_peer() {
        let (logs, _guard) = logging();

        warn_if_nagle_stays_on(Err(io::Error::other("the socket refused")), &peer());

        let text = logs.text();
        assert_eq!(text.lines().count(), 1, "{text}");
        assert!(text.contains("WARN"), "{text}");
        assert!(
            text.contains("an accepted connection kept Nagle's algorithm on"),
            "{text}"
        );
        assert!(text.contains("the socket refused"), "{text}");
        assert!(text.contains("192.0.2.7:4433"), "{text}");
    }

    #[test]
    fn a_connection_whose_nagle_algorithm_was_switched_off_logs_nothing() {
        let (logs, _guard) = logging();

        warn_if_nagle_stays_on(Ok(()), &peer());

        assert_eq!(logs.text(), "");
    }
}

/// A clock a test moves, which stands still between its moves.
fn a_clock() -> Arc<ostrel_backend::ManualClock> {
    Arc::new(ostrel_backend::ManualClock::new(
        ostrel_gateway_proto::identifiers::Ts::try_from(1_800_000_000_000_000).expect("an instant"),
    ))
}

/// Lets the accept loop run until it waits on `clock`. Nothing but the clock can end the wait, so the yields
/// are a failure bound that says what never happened, not a duration anything is ordered by.
async fn until_waiting_on(clock: &ostrel_backend::ManualClock) {
    for _ in 0..10_000 {
        if clock.sleepers() == 1 {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("the accept loop never waited on the clock it was given");
}

#[tokio::test(start_paused = true)]
async fn a_port_that_cannot_accept_tries_again_when_the_clock_reaches_the_pause() {
    let clock = a_clock();
    let a_microsecond = Duration::from_micros(1);
    let attempts = std::sync::atomic::AtomicUsize::new(0);
    let scenario = async {
        until_waiting_on(&clock).await;
        let mut seen = vec![attempts.load(Ordering::SeqCst)];
        clock
            .advance(
                ACCEPT_RETRY
                    .checked_sub(a_microsecond)
                    .expect("the interval is longer"),
            )
            .unwrap();
        seen.push(attempts.load(Ordering::SeqCst));
        assert_eq!(clock.sleepers(), 1, "the port is still waiting, unwoken");
        clock.advance(a_microsecond).unwrap();
        seen
    };

    let (accepted, seen) = tokio::join!(
        accepted_through_errors(&*clock, || {
            let attempt = attempts.fetch_add(1, Ordering::SeqCst);
            async move {
                if attempt == 0 {
                    Err(io::Error::other("out of file descriptors"))
                } else {
                    Ok("a connection")
                }
            }
        }),
        scenario
    );

    assert_eq!(
        (accepted, seen, attempts.load(Ordering::SeqCst)),
        ("a connection", vec![1, 1], 2),
        "one attempt, none a microsecond short of the pause, the second at it"
    );
}

#[tokio::test(start_paused = true)]
async fn an_error_of_one_connection_is_skipped_without_a_pause() {
    let clock = a_clock();
    let attempts = std::sync::atomic::AtomicUsize::new(0);

    let accepted = accepted_through_errors(&*clock, || {
        let attempt = attempts.fetch_add(1, Ordering::SeqCst);
        async move {
            match attempt {
                0 => Err(io::ErrorKind::ConnectionReset.into()),
                1 => Err(io::ErrorKind::ConnectionAborted.into()),
                _ => Ok("a connection"),
            }
        }
    })
    .await;

    assert_eq!(
        (accepted, attempts.load(Ordering::SeqCst), clock.sleepers()),
        ("a connection", 3, 0)
    );
}

fn transport_with_tls(dir: &std::path::Path, name: &str) -> (Transport, String) {
    let issued = crate::test_support::issued(name);
    let tls = crate::test_support::listener_tls(dir, &issued);
    let acceptor =
        crate::node::tls::acceptor("listeners[0]", &tls).expect("the test's own material loads");
    let transport = Transport {
        tls: Some(acceptor.into()),
        ..Transport::from(CONTROL_AND_OPS_STREAM_LIMIT)
    };
    (transport, issued.cert_pem)
}

fn connector_trusting(cert_pem: &str) -> tokio_rustls::TlsConnector {
    use rustls::pki_types::pem::PemObject as _;
    let mut roots = rustls::RootCertStore::empty();
    for cert in rustls::pki_types::CertificateDer::pem_slice_iter(cert_pem.as_bytes()) {
        roots
            .add(cert.expect("a certificate"))
            .expect("the root is usable");
    }
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .expect("protocol versions")
    .with_root_certificates(roots)
    .with_no_client_auth();
    tokio_rustls::TlsConnector::from(Arc::new(config))
}

struct Serving {
    address: SocketAddr,
    stop: oneshot::Sender<()>,
    task: tokio::task::JoinHandle<()>,
    connections: Connections,
}

impl Serving {
    async fn start(transport: Transport, clock: &'static dyn Clock) -> Self {
        let (listener, address) = on_loopback().await;
        let connections = Connections::new();
        let (stop, stopped) = oneshot::channel::<()>();
        let task = tokio::spawn(serving(
            listener,
            connections.clone(),
            clock,
            peer_router(),
            transport,
            async move {
                let _asked = stopped.await;
            },
        ));
        Self {
            address,
            stop,
            task,
            connections,
        }
    }

    async fn finish(self) {
        let _asked = self.stop.send(());
        tokio::time::timeout(PATIENCE, self.task)
            .await
            .expect("serving ends once its clients are gone")
            .expect("serving does not panic");
    }
}

#[tokio::test]
async fn a_port_with_tls_serves_a_client_that_trusts_its_certificate() {
    let dir = tempfile::tempdir().expect("a directory");
    let (transport, cert_pem) = transport_with_tls(dir.path(), "ostrel.test");
    let node = Serving::start(transport, &SystemClock).await;
    let tcp = TcpStream::connect(node.address).await.expect("connects");
    let name = rustls::pki_types::ServerName::try_from("ostrel.test").expect("a name");

    let mut tls = connector_trusting(&cert_pem)
        .connect(name, tcp)
        .await
        .expect("the handshake completes");
    let answer = requested(&mut tls).await;

    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    assert!(answer.ends_with("127.0.0.1"), "{answer}");
    drop(tls);
    node.finish().await;
}

#[tokio::test]
async fn a_port_with_tls_negotiates_http2_for_a_client_that_offers_it() {
    let dir = tempfile::tempdir().expect("a directory");
    let (transport, cert_pem) = transport_with_tls(dir.path(), "ostrel.test");
    let node = Serving::start(transport, &SystemClock).await;
    let tcp = TcpStream::connect(node.address).await.expect("connects");
    let name = rustls::pki_types::ServerName::try_from("ostrel.test").expect("a name");
    let mut config_for_h2 = {
        use rustls::pki_types::pem::PemObject as _;
        let mut roots = rustls::RootCertStore::empty();
        for cert in rustls::pki_types::CertificateDer::pem_slice_iter(cert_pem.as_bytes()) {
            roots.add(cert.expect("a certificate")).expect("a root");
        }
        rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .expect("versions")
        .with_root_certificates(roots)
        .with_no_client_auth()
    };
    config_for_h2.alpn_protocols = vec![b"h2".to_vec()];

    let tls = tokio_rustls::TlsConnector::from(Arc::new(config_for_h2))
        .connect(name, tcp)
        .await
        .expect("the handshake completes");

    assert_eq!(tls.get_ref().1.alpn_protocol(), Some(&b"h2"[..]));
    drop(tls);
    node.finish().await;
}

#[tokio::test]
async fn a_port_with_tls_answers_a_plaintext_client_with_no_http_response() {
    let dir = tempfile::tempdir().expect("a directory");
    let (transport, _cert_pem) = transport_with_tls(dir.path(), "ostrel.test");
    let node = Serving::start(transport, &SystemClock).await;
    let mut plain = TcpStream::connect(node.address).await.expect("connects");
    plain
        .write_all(b"GET /peer HTTP/1.1\r\nHost: node\r\n\r\n")
        .await
        .expect("the request is sent");

    let mut received = Vec::new();
    let ended = tokio::time::timeout(PATIENCE, plain.read_to_end(&mut received))
        .await
        .expect("the node ends a connection that does not speak TLS");

    drop(ended);
    assert!(
        !received.starts_with(b"HTTP/"),
        "a plaintext client got an HTTP answer: {}",
        String::from_utf8_lossy(&received)
    );
    drop(plain);
    node.finish().await;
}

#[tokio::test]
async fn a_port_without_tls_serves_plaintext_beside_a_port_with_tls() {
    let dir = tempfile::tempdir().expect("a directory");
    let (with_tls, _cert_pem) = transport_with_tls(dir.path(), "ostrel.test");
    let secured = Serving::start(with_tls, &SystemClock).await;
    let plain = Serving::start(Transport::from(CONTROL_AND_OPS_STREAM_LIMIT), &SystemClock).await;
    let mut connection = TcpStream::connect(plain.address).await.expect("connects");

    let answer = requested(&mut connection).await;

    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    drop(connection);
    secured.finish().await;
    plain.finish().await;
}

/// The tls handshake of a client is part of the connection that counts against the limit, and a refused
/// connection is closed before the node reads a byte of it.
fn limited_to(max_connections: u32) -> Transport {
    Transport {
        max_connections: Some(max_connections),
        ..Transport::from(CONTROL_AND_OPS_STREAM_LIMIT)
    }
}

async fn ends_without_an_answer(connection: &mut TcpStream) -> Vec<u8> {
    let mut received = Vec::new();
    let _ended = tokio::time::timeout(PATIENCE, connection.read_to_end(&mut received))
        .await
        .expect("the node closes a connection past its limit");
    received
}

#[tokio::test]
async fn a_connection_past_the_limit_is_closed_unanswered_and_the_open_ones_keep_serving() {
    let node = Serving::start(limited_to(2), &SystemClock).await;
    let mut first = TcpStream::connect(node.address).await.expect("connects");
    let mut second = TcpStream::connect(node.address).await.expect("connects");
    assert!(requested(&mut first).await.starts_with("HTTP/1.1 200"));
    assert!(requested(&mut second).await.starts_with("HTTP/1.1 200"));
    let mut third = TcpStream::connect(node.address).await.expect("connects");
    drop(
        third
            .write_all(b"GET /peer HTTP/1.1\r\nHost: node\r\n\r\n")
            .await,
    );

    let received = ends_without_an_answer(&mut third).await;

    assert!(
        received.is_empty(),
        "a connection past the limit was read: {}",
        String::from_utf8_lossy(&received)
    );
    assert!(requested(&mut first).await.starts_with("HTTP/1.1 200"));
    assert!(requested(&mut second).await.starts_with("HTTP/1.1 200"));
    assert_eq!(node.connections.open(), 2);
    drop((first, second, third));
    node.finish().await;
}

#[tokio::test]
async fn a_connection_is_served_again_once_one_of_the_open_ones_has_closed() {
    let node = Serving::start(limited_to(1), &SystemClock).await;
    let mut first = TcpStream::connect(node.address).await.expect("connects");
    assert!(requested(&mut first).await.starts_with("HTTP/1.1 200"));
    drop(first);
    node.connections.none_open().await;

    let mut next = TcpStream::connect(node.address).await.expect("connects");

    assert!(requested(&mut next).await.starts_with("HTTP/1.1 200"));
    drop(next);
    node.finish().await;
}

#[tokio::test]
async fn the_limit_of_one_port_does_not_count_the_connections_of_another() {
    let small = Serving::start(limited_to(1), &SystemClock).await;
    let other = Serving::start(limited_to(1), &SystemClock).await;
    let mut held = TcpStream::connect(small.address).await.expect("connects");
    assert!(requested(&mut held).await.starts_with("HTTP/1.1 200"));

    let mut elsewhere = TcpStream::connect(other.address).await.expect("connects");

    assert!(requested(&mut elsewhere).await.starts_with("HTTP/1.1 200"));
    drop((held, elsewhere));
    small.finish().await;
    other.finish().await;
}

const INTERVAL: Duration = Duration::from_secs(20);
const TIMEOUT: Duration = Duration::from_secs(10);

fn kept_alive() -> Transport {
    Transport {
        keepalive: Some(Keepalive {
            interval: INTERVAL,
            timeout: TIMEOUT,
        }),
        ..Transport::from(CONTROL_AND_OPS_STREAM_LIMIT)
    }
}

fn manual() -> &'static ostrel_backend::ManualClock {
    Box::leak(Box::new(ostrel_backend::ManualClock::new(
        ostrel_gateway_proto::identifiers::Ts::try_from(1_800_000_000_000_000).expect("an instant"),
    )))
}

/// Lets the node's connection ask the clock for its keepalive wait. Nothing but that wait puts a sleeper on
/// the clock of this test, so the yields only bound a failure that says what never happened.
async fn until_a_keepalive_waits(clock: &ostrel_backend::ManualClock, sleepers: usize) {
    for _ in 0..100_000 {
        if clock.sleepers() == sleepers {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("the connection never waited on its keepalive");
}

#[tokio::test]
async fn a_peer_that_answers_no_ping_is_cut_when_the_clock_reaches_the_keepalive_timeout() {
    let clock = manual();
    let node = Serving::start(kept_alive(), clock).await;
    let (mut client, _advertised) = H2Client::connect(node.address).await;
    until_a_keepalive_waits(clock, 1).await;

    clock.advance(INTERVAL).expect("the clock moves");
    let _ping = client
        .until("the keepalive ping", |frame| {
            frame.kind == FRAME_PING && frame.flags & FLAG_ACK == 0
        })
        .await;
    until_a_keepalive_waits(clock, 1).await;
    assert_eq!(
        node.connections.open(),
        1,
        "the connection lives until the timeout"
    );
    clock.advance(TIMEOUT).expect("the clock moves");

    tokio::time::timeout(PATIENCE, node.connections.none_open())
        .await
        .expect("the connection is cut once the clock reaches the timeout");
    drop(client);
    node.finish().await;
}

#[tokio::test]
async fn a_peer_that_answers_the_ping_is_not_cut_at_the_timeout_and_is_pinged_again() {
    let clock = manual();
    let node = Serving::start(kept_alive(), clock).await;
    let (mut client, _advertised) = H2Client::connect(node.address).await;
    until_a_keepalive_waits(clock, 1).await;
    clock.advance(INTERVAL).expect("the clock moves");
    let ping = client
        .until("the keepalive ping", |frame| {
            frame.kind == FRAME_PING && frame.flags & FLAG_ACK == 0
        })
        .await;
    client
        .send(h2_frame(FRAME_PING, FLAG_ACK, 0, &ping.payload))
        .await;
    // The node reads frames in order, so an answer to a request sent after the ping's answer says it read that.
    client.open(1).await;
    let _answered = client
        .until("the answer to the request", |frame| frame.stream == 1)
        .await;
    until_a_keepalive_waits(clock, 1).await;

    clock.advance(INTERVAL).expect("the clock moves");

    let _again = client
        .until("the next keepalive ping", |frame| {
            frame.kind == FRAME_PING && frame.flags & FLAG_ACK == 0
        })
        .await;
    assert_eq!(node.connections.open(), 1);
    drop(client);
    node.finish().await;
}

#[tokio::test]
async fn a_port_with_no_keepalive_sends_no_ping_however_far_the_clock_moves() {
    let clock = manual();
    let node = Serving::start(Transport::from(CONTROL_AND_OPS_STREAM_LIMIT), clock).await;
    let (mut client, _advertised) = H2Client::connect(node.address).await;
    client.open(1).await;
    let _answer = client
        .until("the answer to the request", |frame| frame.stream == 1)
        .await;

    clock.advance(INTERVAL * 10).expect("the clock moves");
    client.open(3).await;
    let seen = client
        .until("the answer to the next request", |frame| {
            frame.kind == FRAME_PING || frame.stream == 3
        })
        .await;

    assert_ne!(seen.kind, FRAME_PING);
    assert_eq!(clock.sleepers(), 0);
    drop(client);
    node.finish().await;
}

const A_MICROSECOND: Duration = Duration::from_micros(1);

fn connector_offering(cert_pem: &str, protocols: &[&[u8]]) -> tokio_rustls::TlsConnector {
    use rustls::pki_types::pem::PemObject as _;
    let mut roots = rustls::RootCertStore::empty();
    for cert in rustls::pki_types::CertificateDer::pem_slice_iter(cert_pem.as_bytes()) {
        roots
            .add(cert.expect("a certificate"))
            .expect("the root is usable");
    }
    let mut config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .expect("protocol versions")
    .with_root_certificates(roots)
    .with_no_client_auth();
    config.alpn_protocols = protocols.iter().map(|protocol| protocol.to_vec()).collect();
    tokio_rustls::TlsConnector::from(Arc::new(config))
}

/// A port that holds one connection, and gives the place of one that sends no request back.
fn bounded(tls: Option<&std::path::Path>) -> (Transport, Option<String>) {
    let plain = Transport {
        first_request_bound: Some(FIRST_REQUEST_BOUND),
        ..limited_to(1)
    };
    match tls {
        None => (plain, None),
        Some(dir) => {
            let (secured, cert_pem) = transport_with_tls(dir, "ostrel.test");
            (
                Transport {
                    tls: secured.tls,
                    ..plain
                },
                Some(cert_pem),
            )
        }
    }
}

async fn is_refused(address: SocketAddr) {
    let mut connection = TcpStream::connect(address).await.expect("connects");
    let received = ends_without_an_answer(&mut connection).await;
    assert!(
        received.is_empty(),
        "a connection past the limit was read: {}",
        String::from_utf8_lossy(&received)
    );
}

/// Moves the clock to a microsecond short of `bound`, shows the place still held, and then to `bound`.
async fn frees_the_place_at(clock: &ostrel_backend::ManualClock, node: &Serving, bound: Duration) {
    clock
        .advance(bound.checked_sub(A_MICROSECOND).expect("a bound"))
        .expect("the clock moves");
    assert_eq!(
        clock.sleepers(),
        1,
        "the wait is not over a microsecond short of its bound"
    );
    assert_eq!(node.connections.open(), 1, "the place is still held");
    clock.advance(A_MICROSECOND).expect("the clock moves");
    tokio::time::timeout(PATIENCE, node.connections.none_open())
        .await
        .expect("the place is given back when the clock reaches the bound");
}

#[tokio::test]
async fn a_plaintext_connection_that_sends_nothing_gives_its_place_back_at_the_first_request_bound()
{
    let clock = manual();
    let (transport, _) = bounded(None);
    let node = Serving::start(transport, clock).await;
    let mut silent = TcpStream::connect(node.address).await.expect("connects");
    until_a_keepalive_waits(clock, 1).await;
    is_refused(node.address).await;

    frees_the_place_at(clock, &node, Duration::from_secs(30)).await;

    assert_eq!(ends_without_an_answer(&mut silent).await, Vec::<u8>::new());
    let mut next = TcpStream::connect(node.address).await.expect("connects");
    assert!(requested(&mut next).await.starts_with("HTTP/1.1 200"));
    drop((silent, next));
    node.finish().await;
}

#[tokio::test]
async fn an_http1_connection_that_sends_no_complete_header_gives_its_place_back_at_the_first_request_bound()
 {
    let clock = manual();
    let (transport, _) = bounded(None);
    let node = Serving::start(transport, clock).await;
    let mut slow = TcpStream::connect(node.address).await.expect("connects");
    slow.write_all(b"GET /peer HTTP/1.1\r\nHost: node\r\n")
        .await
        .expect("a part of the request is sent");
    until_a_keepalive_waits(clock, 1).await;

    frees_the_place_at(clock, &node, Duration::from_secs(30)).await;

    assert_eq!(ends_without_an_answer(&mut slow).await, Vec::<u8>::new());
    node.finish().await;
}

#[tokio::test]
async fn a_tls_client_that_completed_the_handshake_and_sends_nothing_gives_its_place_back_at_the_first_request_bound()
 {
    let clock = manual();
    let dir = tempfile::tempdir().expect("a directory");
    let (transport, cert_pem) = bounded(Some(dir.path()));
    let node = Serving::start(transport, clock).await;
    let tcp = TcpStream::connect(node.address).await.expect("connects");
    let name = rustls::pki_types::ServerName::try_from("ostrel.test").expect("a name");
    let mut tls = connector_offering(&cert_pem.expect("a certificate"), &[b"h2"])
        .connect(name, tcp)
        .await
        .expect("the handshake completes");
    tls.write_all(H2_PREFACE)
        .await
        .expect("the preface is sent");
    tls.write_all(&h2_frame(FRAME_SETTINGS, 0, 0, &[]))
        .await
        .expect("the settings are sent");
    let mut header = [0_u8; 9];
    tls.read_exact(&mut header)
        .await
        .expect("the node, past its handshake, sends its settings");
    until_a_keepalive_waits(clock, 1).await;

    frees_the_place_at(clock, &node, Duration::from_secs(30)).await;

    drop(tls);
    node.finish().await;
}

#[tokio::test]
async fn a_tcp_client_that_never_starts_the_tls_handshake_gives_its_place_back_at_the_handshake_bound()
 {
    let clock = manual();
    let dir = tempfile::tempdir().expect("a directory");
    let (transport, cert_pem) = bounded(Some(dir.path()));
    let node = Serving::start(transport, clock).await;
    let mut silent = TcpStream::connect(node.address).await.expect("connects");
    until_a_keepalive_waits(clock, 1).await;
    is_refused(node.address).await;

    frees_the_place_at(clock, &node, Duration::from_secs(10)).await;

    assert_eq!(ends_without_an_answer(&mut silent).await, Vec::<u8>::new());
    let tcp = TcpStream::connect(node.address).await.expect("connects");
    let name = rustls::pki_types::ServerName::try_from("ostrel.test").expect("a name");
    let mut tls = connector_trusting(&cert_pem.expect("a certificate"))
        .connect(name, tcp)
        .await
        .expect("the handshake completes");
    assert!(requested(&mut tls).await.starts_with("HTTP/1.1 200"));
    drop(tls);
    node.finish().await;
}

const IDLE_BOUND: Duration = Duration::from_secs(30);

fn idling_at_most(bound: Duration) -> Transport {
    Transport {
        http1_idle_bound: Some(bound),
        ..bounded(None).0
    }
}

#[tokio::test]
async fn an_http1_connection_that_answered_a_request_and_idles_gives_its_place_back_at_the_idle_bound()
 {
    let clock = manual();
    let node = Serving::start(idling_at_most(IDLE_BOUND), clock).await;
    let mut idle = TcpStream::connect(node.address).await.expect("connects");
    assert!(requested(&mut idle).await.starts_with("HTTP/1.1 200"));
    until_a_keepalive_waits(clock, 1).await;

    frees_the_place_at(clock, &node, IDLE_BOUND).await;

    assert_eq!(ends_without_an_answer(&mut idle).await, Vec::<u8>::new());
    node.finish().await;
}

#[tokio::test]
async fn a_request_that_arrives_within_the_idle_bound_starts_the_bound_again() {
    let clock = manual();
    let node = Serving::start(idling_at_most(IDLE_BOUND), clock).await;
    let mut working = TcpStream::connect(node.address).await.expect("connects");
    assert!(requested(&mut working).await.starts_with("HTTP/1.1 200"));
    until_a_keepalive_waits(clock, 1).await;
    clock
        .advance(IDLE_BOUND.checked_sub(A_MICROSECOND).expect("a bound"))
        .expect("the clock moves");
    assert!(requested(&mut working).await.starts_with("HTTP/1.1 200"));
    until_a_keepalive_waits(clock, 1).await;

    frees_the_place_at(clock, &node, IDLE_BOUND).await;

    assert_eq!(ends_without_an_answer(&mut working).await, Vec::<u8>::new());
    node.finish().await;
}

#[tokio::test]
async fn a_port_with_no_idle_bound_keeps_the_place_of_an_http1_connection_however_far_the_clock_moves()
 {
    let clock = manual();
    let node = Serving::start(bounded(None).0, clock).await;
    let mut idle = TcpStream::connect(node.address).await.expect("connects");
    assert!(requested(&mut idle).await.starts_with("HTTP/1.1 200"));

    clock.advance(IDLE_BOUND * 100).expect("the clock moves");

    assert!(requested(&mut idle).await.starts_with("HTTP/1.1 200"));
    assert_eq!(node.connections.open(), 1);
    drop(idle);
    node.finish().await;
}

#[tokio::test]
async fn a_connection_that_sent_a_request_keeps_its_place_however_far_the_clock_moves() {
    let clock = manual();
    let (transport, _) = bounded(None);
    let node = Serving::start(transport, clock).await;
    let mut working = TcpStream::connect(node.address).await.expect("connects");
    assert!(requested(&mut working).await.starts_with("HTTP/1.1 200"));

    clock
        .advance(Duration::from_secs(60))
        .expect("the clock moves");

    assert!(requested(&mut working).await.starts_with("HTTP/1.1 200"));
    assert_eq!(node.connections.open(), 1);
    drop(working);
    node.finish().await;
}

#[tokio::test]
async fn a_flood_of_refused_connections_is_logged_once_and_then_counted_each_interval() {
    let (logs, _guard) = logging();
    let clock = manual();
    let node = Serving::start(limited_to(1), clock).await;
    let held = TcpStream::connect(node.address).await.expect("connects");
    until_open(&node.connections, 1).await;

    for _ in 0..50 {
        is_refused(node.address).await;
    }
    let text = logs.text();
    assert_eq!(
        text.matches("a connection was refused").count(),
        1,
        "{text}"
    );
    assert!(text.contains("refused=1"), "{text}");

    clock
        .advance(Duration::from_secs(10))
        .expect("the clock moves");
    is_refused(node.address).await;

    let text = logs.text();
    assert_eq!(
        text.matches("a connection was refused").count(),
        2,
        "{text}"
    );
    assert!(text.contains("refused=50"), "{text}");
    drop(held);
    node.finish().await;
}

#[test]
fn a_data_listener_idles_an_http1_connection_as_long_as_it_waits_on_a_silent_http2_peer() {
    let listener = ostrel_config::ListenerConfig {
        name: "public".to_owned(),
        kind: ostrel_config::ListenerKind::Http,
        bind: HostPort::all_interfaces(7710),
        tls: None,
        expose: vec!["internal".to_owned()],
        require_client_auth: true,
        accept_user_auth: true,
        serve_oauth: None,
        max_connections: 10_000,
        max_concurrent_streams_per_connection: 1_000,
        max_streams_per_user: 64,
        keepalive: ostrel_config::KeepaliveConfig {
            interval: ostrel_config::ConfigDuration::from_secs(7),
            timeout: ostrel_config::ConfigDuration::from_secs(5),
        },
        trusted_proxies: Vec::new(),
        max_message_bytes: ostrel_config::ByteSize::from_mib(32),
        http: None,
    };

    let transport = Transport::of_listener(&listener, None);

    assert_eq!(transport.http1_idle_bound, Some(Duration::from_secs(12)));
}

#[test]
fn the_control_port_and_the_ops_port_set_no_idle_bound() {
    assert_eq!(
        Transport::from(CONTROL_AND_OPS_STREAM_LIMIT).http1_idle_bound,
        None
    );
}

/// Once a request has reached the service, the idle bound is the gap before the next one even where it is shorter
/// than the first request bound: only a first request whose header is incomplete is stretched to the latter.
#[tokio::test]
async fn an_http1_connection_that_answered_a_request_idles_at_the_idle_bound_though_it_is_shorter_than_the_first_request_bound()
 {
    let clock = manual();
    let shorter = Duration::from_secs(5);
    let node = Serving::start(
        Transport {
            first_request_bound: Some(FIRST_REQUEST_BOUND),
            ..idling_at_most(shorter)
        },
        clock,
    )
    .await;
    let mut idle = TcpStream::connect(node.address).await.expect("connects");
    assert!(requested(&mut idle).await.starts_with("HTTP/1.1 200"));
    until_a_keepalive_waits(clock, 1).await;

    frees_the_place_at(clock, &node, shorter).await;

    assert_eq!(ends_without_an_answer(&mut idle).await, Vec::<u8>::new());
    node.finish().await;
}

/// A first request whose header is incomplete has `FIRST_REQUEST_BOUND`, whatever the idle bound of the port is: the
/// idle bound is the gap between two requests.
#[tokio::test]
async fn a_first_request_whose_header_is_incomplete_is_ended_at_the_first_request_bound_though_the_idle_bound_is_shorter()
 {
    let clock = manual();
    let shorter = Duration::from_secs(5);
    let node = Serving::start(
        Transport {
            first_request_bound: Some(FIRST_REQUEST_BOUND),
            ..idling_at_most(shorter)
        },
        clock,
    )
    .await;
    let mut slow = TcpStream::connect(node.address).await.expect("connects");
    slow.write_all(b"GET /peer HTTP/1.1\r\nHost: node\r\n")
        .await
        .expect("a part of the request is sent");
    until_a_keepalive_waits(clock, 2).await;

    clock.advance(shorter).expect("the clock moves");
    assert_eq!(
        clock.sleepers(),
        2,
        "neither the bound of the first request nor the wait of its header ran out at the idle bound"
    );
    assert_eq!(node.connections.open(), 1, "the place is still held");
    clock
        .advance(
            FIRST_REQUEST_BOUND
                .checked_sub(shorter)
                .and_then(|left| left.checked_sub(A_MICROSECOND))
                .expect("a bound"),
        )
        .expect("the clock moves");
    assert_eq!(clock.sleepers(), 2, "one microsecond short of the bound");
    clock.advance(A_MICROSECOND).expect("the clock moves");
    tokio::time::timeout(PATIENCE, node.connections.none_open())
        .await
        .expect("the place is given back when the clock reaches the first request bound");

    assert_eq!(ends_without_an_answer(&mut slow).await, Vec::<u8>::new());
    node.finish().await;
}

/// How far the clock of the reload tests moves: the wait of the reload of a port's TLS material.
const RELOAD: Duration = TLS_RELOAD_INTERVAL;

struct Rotating {
    reloadable: Reloadable,
    tls: ostrel_config::ListenerTls,
    node: Serving,
    clock: &'static ostrel_backend::ManualClock,
    served: String,
    _dir: tempfile::TempDir,
}

impl Rotating {
    async fn start() -> Self {
        let dir = tempfile::tempdir().expect("a directory");
        let issued = crate::test_support::issued("ostrel.test");
        let tls = crate::test_support::listener_tls(dir.path(), &issued);
        let reloadable =
            Reloadable::loaded("listeners[0]", &tls).expect("the test's own material loads");
        let clock = manual();
        let node = Serving::start(
            Transport {
                tls: Some(reloadable.clone()),
                ..Transport::from(CONTROL_AND_OPS_STREAM_LIMIT)
            },
            clock,
        )
        .await;
        until_waits(clock, 1).await;
        Self {
            reloadable,
            tls,
            node,
            clock,
            served: issued.cert_pem,
            _dir: dir,
        }
    }

    /// Replaces the files with the material of a new certificate, and answers what a client trusts that
    /// trusts it.
    fn rotate(&self) -> String {
        let issued = crate::test_support::issued("ostrel.test");
        std::fs::write(&self.tls.cert_file, &issued.cert_pem).expect("written");
        std::fs::write(&self.tls.key_file, &issued.key_pem).expect("written");
        issued.cert_pem
    }

    /// Moves the clock to the next poll of the material, and returns once the poll has been made and the next
    /// one is waited for.
    async fn until_polled(&self) {
        let looked = self.reloadable.looks();
        self.clock.advance(RELOAD).expect("the clock moves");
        until_looks(&self.reloadable, looked + 1).await;
        until_waits(self.clock, 1).await;
    }

    async fn handshake(
        &self,
        trusting: &str,
    ) -> io::Result<tokio_rustls::client::TlsStream<TcpStream>> {
        let tcp = TcpStream::connect(self.node.address)
            .await
            .expect("connects");
        let name = rustls::pki_types::ServerName::try_from("ostrel.test").expect("a name");
        tokio::time::timeout(PATIENCE, connector_trusting(trusting).connect(name, tcp))
            .await
            .expect("the handshake ends")
    }
}

/// Lets the node wait on the clock of the test for `sleepers` waits. Nothing but the waits of the node put a
/// sleeper on this clock, so the yields only bound a failure that says what never happened.
async fn until_waits(clock: &ostrel_backend::ManualClock, sleepers: usize) {
    for _ in 0..100_000 {
        if clock.sleepers() == sleepers {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!(
        "the node never waited on its clock: {} waits",
        clock.sleepers()
    );
}

#[tokio::test]
async fn material_rotated_on_disk_is_served_from_the_poll_after_it_and_not_before() {
    let rotating = Rotating::start().await;
    let rotated = rotating.rotate();

    let before = rotating.handshake(&rotated).await;
    rotating.until_polled().await;
    let after = rotating.handshake(&rotated).await;

    assert!(
        before.is_err(),
        "until the poll the node serves the certificate it started with"
    );
    let mut secured = after.expect("the handshake with the new certificate completes");
    assert!(requested(&mut secured).await.starts_with("HTTP/1.1 200"));
    drop(secured);
    rotating.node.finish().await;
}

#[tokio::test]
async fn a_connection_open_when_the_material_rotates_lives_on_and_the_next_handshake_gets_the_new_material()
 {
    let rotating = Rotating::start().await;
    let mut open = rotating
        .handshake(&rotating.served)
        .await
        .expect("the handshake with the first certificate completes");
    assert!(requested(&mut open).await.starts_with("HTTP/1.1 200"));
    let rotated = rotating.rotate();

    rotating.until_polled().await;

    let answer = requested(&mut open).await;
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    let next = rotating.handshake(&rotated).await;
    assert!(next.is_ok(), "{:?}", next.err());
    let old = rotating.handshake(&rotating.served).await;
    assert!(
        old.is_err(),
        "a client that trusts only the first certificate no longer completes a handshake"
    );
    drop((open, next));
    rotating.node.finish().await;
}

#[tokio::test]
async fn a_handshake_not_begun_when_the_material_rotates_finishes_on_the_material_its_connection_was_accepted_with()
 {
    let rotating = Rotating::start().await;
    let tcp = TcpStream::connect(rotating.node.address)
        .await
        .expect("connects");
    until_open(&rotating.node.connections, 1).await;
    until_waits(rotating.clock, 2).await;
    rotating.rotate();

    rotating.clock.advance(RELOAD).expect("the clock moves");
    until_waits(rotating.clock, 2).await;
    let name = rustls::pki_types::ServerName::try_from("ostrel.test").expect("a name");
    let mut secured = tokio::time::timeout(
        PATIENCE,
        connector_trusting(&rotating.served).connect(name, tcp),
    )
    .await
    .expect("the handshake ends")
    .expect("the connection accepted before the poll is served what it was accepted with");

    assert!(requested(&mut secured).await.starts_with("HTTP/1.1 200"));
    drop(secured);
    rotating.node.finish().await;
}

/// Returns once `looks` looks at the files have ended: a look runs on a thread of its own, so the yields do not
/// bound it and the failure bound is real time.
async fn until_looks(reloadable: &Reloadable, looks: u64) {
    tokio::time::timeout(PATIENCE, async {
        while reloadable.looks() < looks {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap_or_else(|_elapsed| {
        panic!(
            "the look at the files never ended: {} looks, not {looks}",
            reloadable.looks()
        )
    });
}

impl Rotating {
    /// Replaces the certificate file with a named pipe, so that a look at the files blocks until the test writes
    /// the pipe, and returns once the look began: the test's own open of the pipe for writing completes only when
    /// the node's read has opened it.
    async fn hold_the_next_look(&self) -> std::fs::File {
        std::fs::remove_file(&self.tls.cert_file).expect("the file goes");
        let made = std::process::Command::new("mkfifo")
            .arg(&self.tls.cert_file)
            .status()
            .expect("mkfifo runs");
        assert!(made.success(), "the pipe is made");
        let pipe = self.tls.cert_file.clone();
        let writer = tokio::task::spawn_blocking(move || {
            std::fs::OpenOptions::new()
                .write(true)
                .open(pipe)
                .expect("the pipe opens for writing")
        });
        self.clock.advance(RELOAD).expect("the clock moves");
        tokio::time::timeout(PATIENCE, writer)
            .await
            .expect("the node began to read the files")
            .expect("the open ended")
    }

    /// Ends the read that `hold_the_next_look` held with `content`. The node reads the file a second time to make
    /// the acceptor from it, so a regular file with the same content is put in the pipe's place first: the held
    /// read keeps the pipe it opened, and the second read cannot join it or wait for a writer.
    fn end_the_look(&self, mut held: std::fs::File, content: &[u8]) {
        let replacement = self.tls.cert_file.with_extension("replacement");
        std::fs::write(&replacement, content).expect("written");
        std::fs::rename(&replacement, &self.tls.cert_file)
            .expect("the file takes the pipe's place");
        held.write_all(content).expect("the pipe is written");
        drop(held);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_look_at_the_files_that_is_held_open_stalls_no_accept_and_the_new_material_is_served_once_it_ends()
 {
    let rotating = Rotating::start().await;
    let issued = crate::test_support::issued("ostrel.test");
    std::fs::write(&rotating.tls.key_file, &issued.key_pem).expect("written");
    let held = rotating.hold_the_next_look().await;

    let mut secured = rotating
        .handshake(&rotating.served)
        .await
        .expect("a connection accepted while the files are read is served the material it had");
    assert!(requested(&mut secured).await.starts_with("HTTP/1.1 200"));

    let looked = rotating.reloadable.looks();
    rotating.end_the_look(held, issued.cert_pem.as_bytes());
    until_looks(&rotating.reloadable, looked + 1).await;
    let next = rotating.handshake(&issued.cert_pem).await;
    assert!(next.is_ok(), "{:?}", next.err());
    drop((secured, next));
    rotating.node.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_look_at_the_files_that_is_held_open_and_ends_in_material_that_does_not_load_keeps_the_old_material()
 {
    let rotating = Rotating::start().await;
    let held = rotating.hold_the_next_look().await;

    let mut secured = rotating
        .handshake(&rotating.served)
        .await
        .expect("a connection accepted while the files are read is served the material it had");
    assert!(requested(&mut secured).await.starts_with("HTTP/1.1 200"));

    let looked = rotating.reloadable.looks();
    rotating.end_the_look(held, b"this is no certificate");
    until_looks(&rotating.reloadable, looked + 1).await;
    let mut again = rotating
        .handshake(&rotating.served)
        .await
        .expect("the material the node started with is still served");
    assert!(requested(&mut again).await.starts_with("HTTP/1.1 200"));
    drop((secured, again));
    rotating.node.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_look_is_not_begun_while_one_is_still_going_on_and_is_again_once_it_ended() {
    let rotating = Rotating::start().await;
    let held = rotating.hold_the_next_look().await;
    let looked = rotating.reloadable.looks();

    let second = tokio::time::timeout(PATIENCE, begin_look(rotating.reloadable.clone()))
        .await
        .expect("a look that is going on is not waited behind")
        .expect("the thread of the look ends");

    assert_eq!(second, None);
    assert_eq!(rotating.reloadable.looks(), looked);
    rotating.end_the_look(held, rotating.served.as_bytes());
    until_looks(&rotating.reloadable, looked + 1).await;
    let third = tokio::time::timeout(PATIENCE, begin_look(rotating.reloadable.clone()))
        .await
        .expect("the look ends")
        .expect("the thread of the look ends");
    assert!(third.is_some());
    assert_eq!(rotating.reloadable.looks(), looked + 2);
    rotating.node.finish().await;
}

#[tokio::test]
async fn a_look_that_panics_is_said_in_the_log_and_ends_as_no_look() {
    let (logs, _guard) = logging();

    let ended = on_blocking_thread(|| panic!("the read of the files blew up")).await;

    assert_eq!(ended.expect("the panic does not reach the task"), None);
    let text = logs.text();
    assert!(text.contains("ERROR"), "{text}");
    assert!(
        text.contains("a look at the TLS files of a port panicked"),
        "{text}"
    );
}

#[tokio::test]
async fn material_that_cannot_be_loaded_keeps_the_old_material_serving_and_says_so_once() {
    let rotating = Rotating::start().await;
    let (logs, _guard) = logging();
    std::fs::write(&rotating.tls.cert_file, "this is no certificate").expect("written");

    rotating.until_polled().await;
    rotating.until_polled().await;

    let mut secured = rotating
        .handshake(&rotating.served)
        .await
        .expect("the material the node started with is still served");
    assert!(requested(&mut secured).await.starts_with("HTTP/1.1 200"));
    let text = logs.text();
    assert_eq!(
        text.matches("could not be reloaded").count(),
        1,
        "the same bad material is said once: {text}"
    );
    assert!(text.contains("WARN"), "{text}");
    assert!(text.contains("listeners[0].tls.cert_file"), "{text}");
    drop(secured);
    rotating.node.finish().await;
}

#[tokio::test]
async fn material_that_was_refused_is_served_once_it_is_fixed() {
    let rotating = Rotating::start().await;
    std::fs::write(&rotating.tls.cert_file, "this is no certificate").expect("written");
    rotating.until_polled().await;

    let fixed = rotating.rotate();
    rotating.until_polled().await;

    let secured = rotating.handshake(&fixed).await;
    assert!(secured.is_ok(), "{:?}", secured.err());
    drop(secured);
    rotating.node.finish().await;
}

#[test]
fn a_listener_of_either_kind_that_sets_tls_reloads_it() {
    let dir = tempfile::tempdir().expect("a directory");
    for kind in [
        ostrel_config::ListenerKind::Grpc,
        ostrel_config::ListenerKind::Http,
    ] {
        let issued = crate::test_support::issued("ostrel.test");
        let own = dir.path().join(format!("{kind:?}"));
        std::fs::create_dir(&own).expect("a directory");
        let tls = crate::test_support::listener_tls(&own, &issued);
        let mut listener = crate::dev::settings::DevSettings::built_in()
            .config
            .listeners
            .remove(0);
        listener.kind = kind;
        listener.tls = Some(tls.clone());
        let reloadable =
            Reloadable::loaded("listeners[0]", &tls).expect("the test's own material loads");

        let transport = Transport::of_listener(&listener, Some(reloadable));

        assert!(transport.tls.is_some_and(|tls| tls.reloads()), "{kind:?}");
    }
}

fn counted_by(transport: Transport, count: &OpenCount) -> Transport {
    transport.counted(count.clone())
}

#[tokio::test]
async fn a_connection_a_port_serves_is_counted_in_its_gauge_while_it_is_open_and_not_after_the_client_closes_it()
 {
    let count = OpenCount::default();
    let node = Serving::start(
        counted_by(Transport::from(CONTROL_AND_OPS_STREAM_LIMIT), &count),
        &SystemClock,
    )
    .await;
    let mut first = TcpStream::connect(node.address).await.expect("connects");
    let mut second = TcpStream::connect(node.address).await.expect("connects");
    assert!(requested(&mut first).await.starts_with("HTTP/1.1 200"));
    assert!(requested(&mut second).await.starts_with("HTTP/1.1 200"));

    assert_eq!(count.current(), 2);

    drop(first);
    until_open(&node.connections, 1).await;
    assert_eq!(count.current(), 1);
    drop(second);
    node.connections.none_open().await;
    assert_eq!(count.current(), 0);
    node.finish().await;
}

#[tokio::test]
async fn the_count_of_a_port_holds_its_own_connections_and_no_other_ports() {
    let counted = OpenCount::default();
    let counting = Serving::start(
        counted_by(Transport::from(CONTROL_AND_OPS_STREAM_LIMIT), &counted),
        &SystemClock,
    )
    .await;
    let other = Serving::start(Transport::from(CONTROL_AND_OPS_STREAM_LIMIT), &SystemClock).await;
    let mut elsewhere = TcpStream::connect(other.address).await.expect("connects");
    assert!(requested(&mut elsewhere).await.starts_with("HTTP/1.1 200"));
    let mut here = TcpStream::connect(counting.address)
        .await
        .expect("connects");
    assert!(requested(&mut here).await.starts_with("HTTP/1.1 200"));

    assert_eq!(counted.current(), 1);

    drop((elsewhere, here));
    counting.finish().await;
    other.finish().await;
}

#[tokio::test]
async fn a_connection_past_the_limit_is_never_counted_and_the_one_that_holds_the_place_is() {
    let count = OpenCount::default();
    let node = Serving::start(counted_by(limited_to(1), &count), &SystemClock).await;
    let mut held = TcpStream::connect(node.address).await.expect("connects");
    assert!(requested(&mut held).await.starts_with("HTTP/1.1 200"));

    is_refused(node.address).await;

    assert_eq!(count.current(), 1);
    drop(held);
    node.connections.none_open().await;
    assert_eq!(count.current(), 0);
    node.finish().await;
}

#[tokio::test]
async fn a_connection_whose_tls_handshake_fails_is_counted_from_its_accept_and_not_after() {
    let dir = tempfile::tempdir().expect("a directory");
    let (secured, _cert_pem) = transport_with_tls(dir.path(), "ostrel.test");
    let count = OpenCount::default();
    let node = Serving::start(
        counted_by(
            Transport {
                max_connections: Some(1),
                ..secured
            },
            &count,
        ),
        &SystemClock,
    )
    .await;
    let mut client = TcpStream::connect(node.address).await.expect("connects");
    // The port serves its backlog in order, so a second connection refused for want of a place says the first
    // one was accepted, and that its handshake has not ended.
    is_refused(node.address).await;
    assert_eq!(count.current(), 1);

    client
        .write_all(b"GET /peer HTTP/1.1\r\nHost: node\r\n\r\n")
        .await
        .expect("the bytes are sent");

    let _ended = ends_without_an_answer(&mut client).await;
    node.connections.none_open().await;
    assert_eq!(count.current(), 0);
    node.finish().await;
}

#[tokio::test]
async fn a_connection_whose_handler_panics_is_counted_out() {
    let (listener, address) = on_loopback().await;
    let connections = Connections::new();
    let count = OpenCount::default();
    let (stop, stopped) = oneshot::channel::<()>();
    let serving = tokio::spawn(serving(
        listener,
        connections.clone(),
        &SystemClock,
        peer_router().route("/panics", get(panicking)),
        counted_by(Transport::from(CONTROL_AND_OPS_STREAM_LIMIT), &count),
        async move {
            let _asked = stopped.await;
        },
    ));
    let mut client = bounded_connect(address).await;
    assert!(requested(&mut client).await.starts_with("HTTP/1.1 200"));
    assert_eq!(count.current(), 1);
    client
        .write_all(b"GET /panics HTTP/1.1\r\nHost: node\r\n\r\n")
        .await
        .expect("the request is sent");
    let _ended = ends_without_an_answer(&mut client).await;

    connections.none_open().await;

    assert_eq!(count.current(), 0);
    let _asked = stop.send(());
    ends(serving).await;
}

#[tokio::test]
async fn a_connection_the_node_cuts_is_counted_out() {
    let count = OpenCount::default();
    let node = Serving::start(
        counted_by(Transport::from(CONTROL_AND_OPS_STREAM_LIMIT), &count),
        &SystemClock,
    )
    .await;
    let mut client = TcpStream::connect(node.address).await.expect("connects");
    assert!(requested(&mut client).await.starts_with("HTTP/1.1 200"));
    assert_eq!(count.current(), 1);

    assert_eq!(node.connections.cut(), 1);

    let _ended = ends_without_an_answer(&mut client).await;
    node.connections.none_open().await;
    assert_eq!(count.current(), 0);
    node.finish().await;
}

#[tokio::test]
async fn an_idle_connection_closed_by_the_stop_is_counted_out() {
    let count = OpenCount::default();
    let node = Serving::start(
        counted_by(Transport::from(CONTROL_AND_OPS_STREAM_LIMIT), &count),
        &SystemClock,
    )
    .await;
    let mut client = TcpStream::connect(node.address).await.expect("connects");
    assert!(requested(&mut client).await.starts_with("HTTP/1.1 200"));
    assert_eq!(count.current(), 1);
    let connections = node.connections.clone();

    let _asked = node.stop.send(());

    let _ended = ends_without_an_answer(&mut client).await;
    ends(node.task).await;
    assert_eq!(connections.open(), 0);
    assert_eq!(count.current(), 0);
}

#[tokio::test]
async fn a_connection_that_sends_no_request_in_time_is_counted_out_with_its_place() {
    let clock = manual();
    let count = OpenCount::default();
    let (transport, _) = bounded(None);
    let node = Serving::start(counted_by(transport, &count), clock).await;
    let mut silent = TcpStream::connect(node.address).await.expect("connects");
    until_a_keepalive_waits(clock, 1).await;
    is_refused(node.address).await;
    assert_eq!(count.current(), 1);

    frees_the_place_at(clock, &node, Duration::from_secs(30)).await;

    assert_eq!(count.current(), 0);
    drop(silent.shutdown().await);
    node.finish().await;
}
