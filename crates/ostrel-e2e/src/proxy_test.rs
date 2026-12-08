use tokio::net::TcpListener;

use super::*;
use crate::wait::{GRACE, bounded};

/// A backend that answers every line with the line prefixed by its own name.
async fn named_backend(name: &'static str) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port is free");
    let address = listener.local_addr().expect("the listener has an address");
    tokio::spawn(async move {
        while let Ok((mut stream, _peer)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buffer = [0_u8; 64];
                while let Ok(read) = stream.read(&mut buffer).await {
                    if read == 0 {
                        return;
                    }
                    let mut answer = format!("{name}:").into_bytes();
                    answer.extend_from_slice(&buffer[..read]);
                    if stream.write_all(&answer).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    address
}

async fn exchange(stream: &mut TcpStream, message: &str) -> String {
    stream
        .write_all(message.as_bytes())
        .await
        .expect("the relay takes bytes");
    let mut buffer = [0_u8; 64];
    let read = bounded("an answer", GRACE, stream.read(&mut buffer))
        .await
        .expect("the relay answers")
        .expect("the stream reads");
    String::from_utf8_lossy(&buffer[..read]).into_owned()
}

#[tokio::test]
async fn a_connection_is_relayed_to_a_backend_and_back() {
    let proxy = Proxy::start(vec![named_backend("a").await])
        .await
        .expect("the proxy starts");

    let mut stream = TcpStream::connect(proxy.address())
        .await
        .expect("the proxy accepts");

    assert_eq!(exchange(&mut stream, "hi").await, "a:hi");
}

#[tokio::test]
async fn connections_take_the_backends_in_turn() {
    let proxy = Proxy::start(vec![named_backend("a").await, named_backend("b").await])
        .await
        .expect("the proxy starts");

    let mut first = TcpStream::connect(proxy.address()).await.expect("accepted");
    let mut second = TcpStream::connect(proxy.address()).await.expect("accepted");

    let mut answers = vec![
        exchange(&mut first, "x").await,
        exchange(&mut second, "x").await,
    ];
    answers.sort();
    assert_eq!(answers, ["a:x", "b:x"]);
}

#[tokio::test]
async fn a_backend_that_does_not_accept_is_skipped() {
    let dead = tokio::net::TcpSocket::new_v4().expect("a socket");
    dead.bind("127.0.0.1:0".parse().expect("an address"))
        .expect("a port is free");
    let dead_address = dead.local_addr().expect("an address");
    let proxy = Proxy::start(vec![dead_address, named_backend("live").await])
        .await
        .expect("the proxy starts");

    for _connection in 0..3 {
        let mut stream = TcpStream::connect(proxy.address()).await.expect("accepted");
        assert_eq!(exchange(&mut stream, "x").await, "live:x");
    }
}

#[tokio::test]
async fn a_backend_that_is_bound_and_does_not_listen_refuses_the_connection_and_does_not_time_out()
{
    let dead = tokio::net::TcpSocket::new_v4().expect("a socket");
    dead.bind("127.0.0.1:0".parse().expect("an address"))
        .expect("a port is free");
    let dead_address = dead.local_addr().expect("an address");

    let skipped = connect(dead_address).await;

    let Err(Unreachable::Failed(error)) = skipped else {
        panic!("expected the connection to be refused, got {skipped:?}");
    };
    assert_eq!(error.kind(), std::io::ErrorKind::ConnectionRefused);
}

#[tokio::test]
async fn pointing_the_relay_elsewhere_moves_only_the_connections_made_afterwards() {
    let proxy = Proxy::start(vec![named_backend("old").await])
        .await
        .expect("the proxy starts");
    let mut before = TcpStream::connect(proxy.address()).await.expect("accepted");
    assert_eq!(exchange(&mut before, "x").await, "old:x");

    proxy.point_at(vec![named_backend("new").await]);
    let mut after = TcpStream::connect(proxy.address()).await.expect("accepted");

    assert_eq!(exchange(&mut before, "y").await, "old:y");
    assert_eq!(exchange(&mut after, "y").await, "new:y");
}

#[tokio::test]
async fn cutting_closes_the_connections_that_are_open() {
    let proxy = Proxy::start(vec![named_backend("a").await])
        .await
        .expect("the proxy starts");
    let mut stream = TcpStream::connect(proxy.address()).await.expect("accepted");
    assert_eq!(exchange(&mut stream, "x").await, "a:x");

    proxy.cut_connections();

    let mut buffer = [0_u8; 8];
    let read = bounded("the close", GRACE, stream.read(&mut buffer))
        .await
        .expect("the connection ends");
    assert!(matches!(read, Ok(0) | Err(_)), "{read:?}");
}

#[tokio::test]
async fn swallowing_keeps_the_connection_open_and_answers_nothing_until_it_forwards_again() {
    let proxy = Proxy::start(vec![named_backend("a").await])
        .await
        .expect("the proxy starts");
    let mut stream = TcpStream::connect(proxy.address()).await.expect("accepted");
    assert_eq!(exchange(&mut stream, "x").await, "a:x");

    proxy.swallow();
    stream
        .write_all(b"lost")
        .await
        .expect("the relay takes bytes");
    let mut buffer = [0_u8; 64];
    let silence = tokio::time::timeout(Duration::from_millis(300), stream.read(&mut buffer)).await;
    assert!(
        silence.is_err(),
        "a swallowed message is answered: {silence:?}"
    );

    proxy.forward();
    assert_eq!(exchange(&mut stream, "back").await, "a:back");
}

#[tokio::test]
async fn the_relay_counts_the_connections_it_accepted() {
    let proxy = Proxy::start(vec![named_backend("a").await])
        .await
        .expect("the proxy starts");
    let mut first = TcpStream::connect(proxy.address()).await.expect("accepted");
    let mut second = TcpStream::connect(proxy.address()).await.expect("accepted");
    exchange(&mut first, "x").await;
    exchange(&mut second, "x").await;

    assert_eq!(proxy.accepted(), 2);
}
