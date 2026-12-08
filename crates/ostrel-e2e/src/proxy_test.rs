use std::sync::{Arc, Mutex, PoisonError};

use tokio::net::TcpListener;

use super::*;
use crate::wait::{GRACE, bounded, until};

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
    until("the message swallowed", GRACE, || async {
        (proxy.swallowed() == 1).then_some(())
    })
    .await
    .expect("the relay reads the message and drops it");

    proxy.forward();
    assert_eq!(
        exchange(&mut stream, "back").await,
        "a:back",
        "the first answer is the one to the message sent after the swallowed one"
    );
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

/// A backend that answers every chunk with the chunk.
async fn echo_backend() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port is free");
    let address = listener.local_addr().expect("the listener has an address");
    tokio::spawn(async move {
        while let Ok((mut stream, _peer)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buffer = [0_u8; 64];
                while let Ok(read) = stream.read(&mut buffer).await {
                    if read == 0 || stream.write_all(&buffer[..read]).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    address
}

async fn until_held(proxy: &Proxy, count: usize) {
    until("the relay holding chunks", GRACE, || async {
        (proxy.held_commands() == count).then_some(())
    })
    .await
    .expect("the relay holds exactly what was sent");
}

async fn read_exactly(stream: &mut TcpStream, count: usize) -> Vec<u8> {
    let mut received = vec![0_u8; count];
    bounded("the bytes", GRACE, stream.read_exact(&mut received))
        .await
        .expect("the bytes arrive")
        .expect("the stream reads");
    received
}

fn would_block(stream: &TcpStream) -> bool {
    let mut buffer = [0_u8; 8];
    matches!(stream.try_read(&mut buffer), Err(ref error) if error.kind() == std::io::ErrorKind::WouldBlock)
}

#[tokio::test]
async fn what_is_held_is_delivered_in_order_after_the_release_and_not_before() {
    let proxy = Proxy::start(vec![echo_backend().await])
        .await
        .expect("the proxy starts");
    let mut stream = TcpStream::connect(proxy.address()).await.expect("accepted");
    stream.write_all(b"0").await.expect("the relay takes bytes");
    assert_eq!(read_exactly(&mut stream, 1).await, b"0");

    proxy.hold().await;
    stream.write_all(b"a").await.expect("the relay takes bytes");
    until_held(&proxy, 1).await;
    stream.write_all(b"b").await.expect("the relay takes bytes");
    assert!(would_block(&stream), "a held chunk came back");

    proxy.release();
    assert_eq!(read_exactly(&mut stream, 2).await, b"ab");
    until_held(&proxy, 0).await;
}

#[tokio::test]
async fn the_count_is_the_chunks_held_one_per_connection_and_falls_to_zero_when_they_are_released()
{
    let proxy = Proxy::start(vec![echo_backend().await])
        .await
        .expect("the proxy starts");
    let mut first = TcpStream::connect(proxy.address()).await.expect("accepted");
    let mut second = TcpStream::connect(proxy.address()).await.expect("accepted");
    assert_eq!(proxy.held_commands(), 0);

    proxy.hold().await;
    first.write_all(b"x").await.expect("the relay takes bytes");
    until_held(&proxy, 1).await;
    second.write_all(b"y").await.expect("the relay takes bytes");
    until_held(&proxy, 2).await;

    proxy.release();
    assert_eq!(read_exactly(&mut first, 1).await, b"x");
    assert_eq!(read_exactly(&mut second, 1).await, b"y");
    until_held(&proxy, 0).await;
}

#[tokio::test]
async fn a_chunk_on_its_way_back_is_held_and_counted_as_well() {
    let backend = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port is free");
    let proxy = Proxy::start(vec![backend.local_addr().expect("an address")])
        .await
        .expect("the proxy starts");
    let mut client = TcpStream::connect(proxy.address()).await.expect("accepted");
    let (mut server, _peer) = backend.accept().await.expect("the relay connects");
    client.write_all(b"q").await.expect("the relay takes bytes");
    let mut question = [0_u8; 1];
    server.read_exact(&mut question).await.expect("it arrives");

    proxy.hold().await;
    server.write_all(b"r").await.expect("the relay takes bytes");
    until("the relay holding the answer", GRACE, || async {
        (proxy.held_replies() == 1).then_some(())
    })
    .await
    .expect("the answer is held");
    assert!(would_block(&client), "a held answer came through");

    proxy.release();
    assert_eq!(read_exactly(&mut client, 1).await, b"r");
}

#[tokio::test]
async fn a_connection_made_while_the_relay_holds_is_held_too() {
    let proxy = Proxy::start(vec![echo_backend().await])
        .await
        .expect("the proxy starts");
    proxy.hold().await;

    let mut stream = TcpStream::connect(proxy.address()).await.expect("accepted");
    stream.write_all(b"z").await.expect("the relay takes bytes");
    until_held(&proxy, 1).await;

    proxy.release();
    assert_eq!(read_exactly(&mut stream, 1).await, b"z");
}

#[tokio::test]
async fn a_held_answer_is_not_counted_as_a_held_command_and_a_held_command_is_not_counted_as_a_held_answer()
 {
    let backend = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port is free");
    let proxy = Proxy::start(vec![backend.local_addr().expect("an address")])
        .await
        .expect("the proxy starts");
    let mut client = TcpStream::connect(proxy.address()).await.expect("accepted");
    let (mut server, _peer) = backend.accept().await.expect("the relay connects");

    proxy.hold().await;
    server.write_all(b"r").await.expect("the relay takes bytes");
    until("the relay holding the answer", GRACE, || async {
        (proxy.held_replies() == 1).then_some(())
    })
    .await
    .expect("the answer is held");
    assert_eq!(proxy.held_commands(), 0, "an answer counted as a command");

    client.write_all(b"q").await.expect("the relay takes bytes");
    until("the relay holding the command", GRACE, || async {
        (proxy.held_commands() == 1).then_some(())
    })
    .await
    .expect("the command is held");
    assert_eq!(proxy.held_replies(), 1, "a command counted as an answer");

    proxy.release();
    assert_eq!(read_exactly(&mut client, 1).await, b"r");
    let mut question = [0_u8; 1];
    server.read_exact(&mut question).await.expect("it arrives");
}

async fn until_holding(proxy: &Proxy) {
    bounded("the hold beginning", GRACE, proxy.until_holding())
        .await
        .expect("the relay began to hold");
}

#[tokio::test]
async fn a_hold_from_a_command_lets_the_commands_before_it_cross_and_be_answered() {
    let proxy = Proxy::start(vec![echo_backend().await])
        .await
        .expect("the proxy starts");
    proxy.hold_from(|chunk| chunk == b"stop");
    let mut stream = TcpStream::connect(proxy.address()).await.expect("accepted");

    stream.write_all(b"0").await.expect("the relay takes bytes");
    assert_eq!(read_exactly(&mut stream, 1).await, b"0");
    stream.write_all(b"1").await.expect("the relay takes bytes");
    assert_eq!(read_exactly(&mut stream, 1).await, b"1");

    assert_eq!(proxy.held_commands(), 0);
}

#[tokio::test]
async fn a_hold_from_a_command_holds_that_command_and_every_one_after_it_on_every_connection_until_the_release()
 {
    let proxy = Proxy::start(vec![echo_backend().await])
        .await
        .expect("the proxy starts");
    proxy.hold_from(|chunk| chunk == b"stop");
    let mut first = TcpStream::connect(proxy.address()).await.expect("accepted");
    let mut second = TcpStream::connect(proxy.address()).await.expect("accepted");
    first.write_all(b"0").await.expect("the relay takes bytes");
    assert_eq!(read_exactly(&mut first, 1).await, b"0");

    first
        .write_all(b"stop")
        .await
        .expect("the relay takes bytes");
    until_holding(&proxy).await;
    until_held(&proxy, 1).await;
    first
        .write_all(b"later")
        .await
        .expect("the relay takes bytes");
    second
        .write_all(b"other")
        .await
        .expect("the relay takes bytes");
    until_held(&proxy, 2).await;
    assert!(would_block(&first), "a held command came back");
    assert!(would_block(&second), "a held command came back");

    proxy.release();
    assert_eq!(read_exactly(&mut first, 9).await, b"stoplater");
    assert_eq!(read_exactly(&mut second, 5).await, b"other");
    until_held(&proxy, 0).await;
}

#[tokio::test]
async fn a_hold_from_a_command_no_chunk_matches_holds_nothing() {
    let proxy = Proxy::start(vec![echo_backend().await])
        .await
        .expect("the proxy starts");
    proxy.hold_from(|chunk| chunk == b"never");
    let mut stream = TcpStream::connect(proxy.address()).await.expect("accepted");

    for command in [b"a", b"b", b"c"] {
        stream
            .write_all(command)
            .await
            .expect("the relay takes bytes");
        assert_eq!(read_exactly(&mut stream, 1).await, command);
    }

    assert_eq!(proxy.held_commands(), 0);
    assert_eq!(proxy.held_replies(), 0);
}

#[tokio::test]
async fn a_hold_from_a_command_ends_at_the_release_and_a_second_match_crosses() {
    let proxy = Proxy::start(vec![echo_backend().await])
        .await
        .expect("the proxy starts");
    proxy.hold_from(|chunk| chunk == b"stop");
    let mut stream = TcpStream::connect(proxy.address()).await.expect("accepted");
    stream
        .write_all(b"stop")
        .await
        .expect("the relay takes bytes");
    until_holding(&proxy).await;
    until_held(&proxy, 1).await;
    proxy.release();
    assert_eq!(read_exactly(&mut stream, 4).await, b"stop");

    stream
        .write_all(b"stop")
        .await
        .expect("the relay takes bytes");

    assert_eq!(read_exactly(&mut stream, 4).await, b"stop");
    assert_eq!(proxy.held_commands(), 0);
}

#[tokio::test]
async fn a_hold_from_a_command_is_not_begun_by_what_a_backend_sends() {
    let backend = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port is free");
    let proxy = Proxy::start(vec![backend.local_addr().expect("an address")])
        .await
        .expect("the proxy starts");
    proxy.hold_from(|chunk| chunk == b"stop");
    let mut client = TcpStream::connect(proxy.address()).await.expect("accepted");
    let (mut server, _peer) = backend.accept().await.expect("the relay connects");

    server
        .write_all(b"stop")
        .await
        .expect("the relay takes bytes");
    assert_eq!(read_exactly(&mut client, 4).await, b"stop");
    client.write_all(b"q").await.expect("the relay takes bytes");
    let mut question = [0_u8; 1];
    server.read_exact(&mut question).await.expect("it arrives");

    assert_eq!(proxy.held_replies(), 0);
    assert_eq!(proxy.held_commands(), 0);
}

#[tokio::test]
async fn an_observer_sees_every_chunk_a_client_sends_in_order_including_the_held_ones_and_none_a_backend_sends()
 {
    let backend = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port is free");
    let proxy = Proxy::start(vec![backend.local_addr().expect("an address")])
        .await
        .expect("the proxy starts");
    let seen = Arc::new(Mutex::new(Vec::<Vec<u8>>::new()));
    let recording = Arc::clone(&seen);
    proxy.observe(move |chunk| {
        recording
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(chunk.to_vec());
    });
    let mut client = TcpStream::connect(proxy.address()).await.expect("accepted");
    let (mut server, _peer) = backend.accept().await.expect("the relay connects");
    server
        .write_all(b"pushed")
        .await
        .expect("the relay takes bytes");
    assert_eq!(read_exactly(&mut client, 6).await, b"pushed");

    client.write_all(b"a").await.expect("the relay takes bytes");
    let mut first = [0_u8; 1];
    server.read_exact(&mut first).await.expect("it arrives");
    proxy.hold().await;
    client.write_all(b"b").await.expect("the relay takes bytes");
    until_held(&proxy, 1).await;

    let observed = seen.lock().unwrap_or_else(PoisonError::into_inner).clone();
    assert_eq!(observed, [b"a".to_vec(), b"b".to_vec()]);
}

#[tokio::test]
async fn a_commands_hold_from_a_command_holds_what_clients_send_and_lets_what_a_backend_sends_through()
 {
    let backend = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port is free");
    let proxy = Proxy::start(vec![backend.local_addr().expect("an address")])
        .await
        .expect("the proxy starts");
    proxy.hold_commands_from(|chunk| chunk == b"stop");
    let mut client = TcpStream::connect(proxy.address()).await.expect("accepted");
    let (mut server, _peer) = backend.accept().await.expect("the relay connects");
    client
        .write_all(b"stop")
        .await
        .expect("the relay takes bytes");
    until_holding(&proxy).await;
    until_held(&proxy, 1).await;

    server
        .write_all(b"pushed")
        .await
        .expect("the relay takes bytes");
    assert_eq!(read_exactly(&mut client, 6).await, b"pushed");
    assert_eq!(proxy.held_replies(), 0);

    proxy.release();
    let mut forwarded = [0_u8; 4];
    server
        .read_exact(&mut forwarded)
        .await
        .expect("the held commands arrive");
    assert_eq!(&forwarded, b"stop");
}

const PING: &[u8] = b"*1\r\n$4\r\nPING\r\n";
const SET: &[u8] = b"*3\r\n$3\r\nSET\r\n$1\r\nk\r\n$1\r\nv\r\n";
const STOP: &[u8] = b"*1\r\n$4\r\nSTOP\r\n";

#[tokio::test]
async fn a_hold_from_a_redis_command_begins_at_a_command_second_in_its_chunk_and_holds_the_whole_chunk() {
    let proxy = Proxy::start(vec![echo_backend().await])
        .await
        .expect("the proxy starts");
    proxy.hold_from_redis_command(|command| command == STOP);
    let mut stream = TcpStream::connect(proxy.address()).await.expect("accepted");
    let chunk = [PING, STOP].concat();

    stream
        .write_all(&chunk)
        .await
        .expect("the relay takes bytes");
    until_holding(&proxy).await;
    until_held(&proxy, 1).await;

    assert!(
        would_block(&stream),
        "the command before the matching one crossed"
    );
    proxy.release();
    assert_eq!(read_exactly(&mut stream, chunk.len()).await, chunk);
}

#[tokio::test]
async fn a_hold_from_a_redis_command_lets_the_chunks_before_its_chunk_cross_and_be_answered() {
    let proxy = Proxy::start(vec![echo_backend().await])
        .await
        .expect("the proxy starts");
    proxy.hold_from_redis_command(|command| command == STOP);
    let mut stream = TcpStream::connect(proxy.address()).await.expect("accepted");

    stream
        .write_all(PING)
        .await
        .expect("the relay takes bytes");
    assert_eq!(read_exactly(&mut stream, PING.len()).await, PING);
    stream
        .write_all(STOP)
        .await
        .expect("the relay takes bytes");

    until_holding(&proxy).await;
    until_held(&proxy, 1).await;
}

#[tokio::test]
async fn a_hold_from_a_redis_command_that_no_command_of_a_chunk_matches_holds_nothing() {
    let proxy = Proxy::start(vec![echo_backend().await])
        .await
        .expect("the proxy starts");
    proxy.hold_from_redis_command(|command| command == STOP);
    let mut stream = TcpStream::connect(proxy.address()).await.expect("accepted");
    let chunk = [PING, SET].concat();

    stream
        .write_all(&chunk)
        .await
        .expect("the relay takes bytes");

    assert_eq!(read_exactly(&mut stream, chunk.len()).await, chunk);
    assert_eq!(proxy.held_commands(), 0);
}

#[tokio::test]
async fn a_redis_commands_hold_from_a_command_second_in_its_chunk_lets_what_a_backend_sends_through() {
    let backend = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port is free");
    let proxy = Proxy::start(vec![backend.local_addr().expect("an address")])
        .await
        .expect("the proxy starts");
    proxy.hold_redis_commands_from(|command| command == STOP);
    let mut client = TcpStream::connect(proxy.address()).await.expect("accepted");
    let (mut server, _peer) = backend.accept().await.expect("the relay connects");
    let chunk = [PING, STOP].concat();
    client
        .write_all(&chunk)
        .await
        .expect("the relay takes bytes");
    until_holding(&proxy).await;
    until_held(&proxy, 1).await;

    server
        .write_all(b"pushed")
        .await
        .expect("the relay takes bytes");
    assert_eq!(read_exactly(&mut client, 6).await, b"pushed");

    proxy.release();
    let mut forwarded = vec![0_u8; chunk.len()];
    server
        .read_exact(&mut forwarded)
        .await
        .expect("the held chunk arrives");
    assert_eq!(forwarded, chunk);
}
