use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::ConnectInfo;
use axum::routing::get;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio::sync::{Notify, oneshot};

use super::*;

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
async fn requested(connection: &mut TcpStream) -> String {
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

    assert_eq!(refused.kind(), std::io::ErrorKind::ConnectionRefused);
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
    assert_eq!(failed.source.kind(), std::io::ErrorKind::AddrInUse);
}

#[tokio::test]
async fn an_address_taken_by_another_listener_is_a_bind_that_failed_naming_it() {
    let (_taken, address) = on_loopback().await;
    let host_port = address.to_string().parse().expect("an address");

    let failed = bound(&host_port).await.err();

    let failed = failed.expect("the port is taken");
    assert_eq!(failed.address, address.to_string());
    assert_eq!(failed.source.kind(), std::io::ErrorKind::AddrInUse);
    assert_eq!(
        failed.to_string(),
        format!("cannot bind {address}: {}", failed.source)
    );
}

#[tokio::test]
async fn a_router_is_served_with_the_peer_address_attached() {
    let (listener, address) = on_loopback().await;
    let (stop, stopped) = oneshot::channel::<()>();
    let serving = tokio::spawn(serving(listener, peer_router(), async move {
        let _asked = stopped.await;
    }));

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
    let serving = tokio::spawn(serving(listener, router, async move {
        let _asked = stopped.await;
    }));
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
        (true, address.to_string(), std::io::ErrorKind::AddrInUse),
        "{refused}"
    );
}
