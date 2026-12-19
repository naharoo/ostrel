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
async fn the_relay_names_the_backends_it_goes_to_and_a_relay_with_none_closes_what_it_accepts() {
    let backend = named_backend("a").await;
    let proxy = Proxy::start(vec![backend]).await.expect("the proxy starts");
    assert_eq!(proxy.backends(), vec![backend]);

    proxy.point_at(Vec::new());
    assert_eq!(proxy.backends(), Vec::<SocketAddr>::new());
    let mut stream = TcpStream::connect(proxy.address()).await.expect("accepted");
    let mut buffer = [0_u8; 8];
    let read = bounded("the close", GRACE, stream.read(&mut buffer))
        .await
        .expect("the relay closes the connection");
    assert_eq!(read.expect("a clean close"), 0);

    proxy.point_at(vec![backend]);
    let mut again = TcpStream::connect(proxy.address()).await.expect("accepted");
    assert_eq!(exchange(&mut again, "x").await, "a:x");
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
async fn swallowing_the_open_connections_leaves_the_ones_made_after_it_relayed() {
    let proxy = Proxy::start(vec![named_backend("a").await])
        .await
        .expect("the proxy starts");
    let mut old = TcpStream::connect(proxy.address()).await.expect("accepted");
    assert_eq!(exchange(&mut old, "x").await, "a:x");

    proxy.swallow_open_connections();
    let mut new = TcpStream::connect(proxy.address()).await.expect("accepted");

    assert_eq!(exchange(&mut new, "fresh").await, "a:fresh");
    old.write_all(b"lost").await.expect("the relay takes bytes");
    until(
        "the message of the old connection swallowed",
        GRACE,
        || async { (proxy.swallowed() == 1).then_some(()) },
    )
    .await
    .expect("the relay reads the message and drops it");
    assert_eq!(exchange(&mut new, "again").await, "a:again");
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

async fn accepted_by(backend: &TcpListener) -> TcpStream {
    bounded("the relay connecting", GRACE, backend.accept())
        .await
        .expect("the relay connected")
        .expect("the listener accepts")
        .0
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

/// Whether the first thing `stream` reads is its end: the bytes a peer wrote before it closed come ahead of the
/// close, which is a clean one because the relay's side of the connection has nothing unread.
async fn ends_with_nothing_read(stream: &mut TcpStream) -> bool {
    let mut buffer = [0_u8; 8];
    let read = bounded("the close", GRACE, stream.read(&mut buffer))
        .await
        .expect("the connection ends");
    matches!(read, Ok(0))
}

#[tokio::test]
async fn a_delayed_relay_forwards_a_chunk_in_each_direction() {
    let backend = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port is free");
    let proxy = Proxy::start_delayed(
        vec![backend.local_addr().expect("an address")],
        Duration::from_millis(1),
    )
    .await
    .expect("the proxy starts");
    let mut client = TcpStream::connect(proxy.address()).await.expect("accepted");
    let mut server = accepted_by(&backend).await;

    client.write_all(b"q").await.expect("the relay takes bytes");
    assert_eq!(read_exactly(&mut server, 1).await, b"q");
    server.write_all(b"a").await.expect("the relay takes bytes");
    assert_eq!(read_exactly(&mut client, 1).await, b"a");
}

/// The relay writes a chunk it read before it reads the next one unless it delays it, so once it read the second
/// chunk the first was written or queued; the cut that follows closes the backend's connection after whatever was
/// written on it.
#[tokio::test]
async fn a_delayed_relay_reads_the_next_chunk_while_the_one_before_it_waits_and_writes_neither_before_its_delay()
 {
    let backend = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port is free");
    let proxy = Proxy::start_delayed(
        vec![backend.local_addr().expect("an address")],
        Duration::from_hours(1),
    )
    .await
    .expect("the proxy starts");
    let read = Arc::new(AtomicUsize::new(0));
    let counting = Arc::clone(&read);
    proxy.observe(move |_chunk| {
        counting.fetch_add(1, Ordering::SeqCst);
    });
    let mut client = TcpStream::connect(proxy.address()).await.expect("accepted");
    let mut server = accepted_by(&backend).await;

    client.write_all(b"a").await.expect("the relay takes bytes");
    until("the relay reading the first chunk", GRACE, || async {
        (read.load(Ordering::SeqCst) == 1).then_some(())
    })
    .await
    .expect("the relay reads the first chunk");
    client.write_all(b"b").await.expect("the relay takes bytes");
    until("the relay reading the second chunk", GRACE, || async {
        (read.load(Ordering::SeqCst) == 2).then_some(())
    })
    .await
    .expect("the relay reads the second chunk while the first waits");
    proxy.cut_connections();

    assert!(
        ends_with_nothing_read(&mut server).await,
        "a chunk crossed before its delay"
    );
}

#[tokio::test]
async fn a_delayed_relay_delivers_every_byte_in_the_order_it_read_them_in_both_directions() {
    let proxy = Proxy::start_delayed(vec![echo_backend().await], Duration::from_millis(5))
        .await
        .expect("the proxy starts");
    let mut stream = TcpStream::connect(proxy.address()).await.expect("accepted");
    let message: Vec<u8> = (0..4_000_u32).flat_map(u32::to_le_bytes).collect();
    let (mut reading, mut writing) = stream.split();

    let sending = async {
        for piece in message.chunks(61) {
            writing
                .write_all(piece)
                .await
                .expect("the relay takes bytes");
        }
    };
    let receiving = async {
        let mut echoed = vec![0_u8; message.len()];
        bounded("the echo", GRACE, reading.read_exact(&mut echoed))
            .await
            .expect("the echo arrives")
            .expect("the stream reads");
        echoed
    };
    let ((), echoed) = tokio::join!(sending, receiving);

    assert_eq!(echoed, message);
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
    let mut server = accepted_by(&backend).await;
    client.write_all(b"q").await.expect("the relay takes bytes");
    read_exactly(&mut server, 1).await;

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
    let mut server = accepted_by(&backend).await;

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
    read_exactly(&mut server, 1).await;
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

    stream
        .write_all(b"stop")
        .await
        .expect("the relay takes bytes");
    until_holding(&proxy).await;
    until_held(&proxy, 1).await;

    assert!(would_block(&stream), "the matching command was answered");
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
    let mut server = accepted_by(&backend).await;

    server
        .write_all(b"stop")
        .await
        .expect("the relay takes bytes");
    assert_eq!(read_exactly(&mut client, 4).await, b"stop");
    client.write_all(b"q").await.expect("the relay takes bytes");
    read_exactly(&mut server, 1).await;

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
    let mut server = accepted_by(&backend).await;
    server
        .write_all(b"pushed")
        .await
        .expect("the relay takes bytes");
    assert_eq!(read_exactly(&mut client, 6).await, b"pushed");

    client.write_all(b"a").await.expect("the relay takes bytes");
    read_exactly(&mut server, 1).await;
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
    let mut server = accepted_by(&backend).await;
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
    assert_eq!(read_exactly(&mut server, 4).await, b"stop");
}

const PING: &[u8] = b"*1\r\n$4\r\nPING\r\n";
const SET: &[u8] = b"*3\r\n$3\r\nSET\r\n$1\r\nk\r\n$1\r\nv\r\n";
const STOP: &[u8] = b"*1\r\n$4\r\nSTOP\r\n";

#[tokio::test]
async fn a_hold_from_a_redis_command_begins_at_a_command_second_in_its_chunk_and_holds_the_whole_chunk()
 {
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

    stream.write_all(PING).await.expect("the relay takes bytes");
    assert_eq!(read_exactly(&mut stream, PING.len()).await, PING);
    stream.write_all(STOP).await.expect("the relay takes bytes");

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
async fn a_redis_commands_hold_from_a_command_second_in_its_chunk_lets_what_a_backend_sends_through()
 {
    let backend = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port is free");
    let proxy = Proxy::start(vec![backend.local_addr().expect("an address")])
        .await
        .expect("the proxy starts");
    proxy.hold_redis_commands_from(|command| command == STOP);
    let mut client = TcpStream::connect(proxy.address()).await.expect("accepted");
    let mut server = accepted_by(&backend).await;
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
    assert_eq!(read_exactly(&mut server, chunk.len()).await, chunk);
}

/// The bytes a client writes to open a connection and `streams` streams, with a setting and a window update
/// among them that open none.
fn client_bytes(streams: u32) -> Vec<u8> {
    let mut bytes = crate::h2_streams::PREFACE.to_vec();
    bytes.extend([0, 0, 0, 4, 0, 0, 0, 0, 0]);
    bytes.extend([0, 0, 4, 8, 0, 0, 0, 0, 0, 0, 0, 0, 1]);
    for stream in 0..streams {
        bytes.extend([0, 0, 0, 1, 0]);
        bytes.extend((stream * 2 + 1).to_be_bytes());
    }
    bytes
}

async fn until_replies_held(proxy: &Proxy, count: usize) {
    until("the relay holding replies", GRACE, || async {
        (proxy.held_replies() == count).then_some(())
    })
    .await
    .expect("the relay holds exactly what the backend sent");
}

#[tokio::test]
async fn what_a_backend_sends_is_held_until_the_client_has_opened_the_streams_asked_for() {
    let backend = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port is free");
    let proxy = Proxy::start(vec![backend.local_addr().expect("an address")])
        .await
        .expect("the proxy starts");
    proxy.hold_replies_until_streams_opened(2);
    let mut client = TcpStream::connect(proxy.address()).await.expect("accepted");
    let mut node = accepted_by(&backend).await;
    let first = client_bytes(1);

    client
        .write_all(&first)
        .await
        .expect("the relay takes bytes");
    node.write_all(b"settings")
        .await
        .expect("the backend writes");
    until_replies_held(&proxy, 1).await;

    assert_eq!(
        read_exactly(&mut node, first.len()).await,
        first,
        "what the client sends crosses while the replies are held"
    );
    assert!(would_block(&client), "a stream is missing");
    client
        .write_all(&[0, 0, 0, 1, 0, 0, 0, 0, 3])
        .await
        .expect("the relay takes bytes");
    assert_eq!(read_exactly(&mut client, 8).await, b"settings");
    until_replies_held(&proxy, 0).await;
}

#[tokio::test]
async fn the_hold_of_the_next_connection_does_not_reach_the_connections_after_it() {
    let backend = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port is free");
    let proxy = Proxy::start(vec![backend.local_addr().expect("an address")])
        .await
        .expect("the proxy starts");
    proxy.hold_replies_until_streams_opened(2);
    let _held = TcpStream::connect(proxy.address()).await.expect("accepted");
    let _held_node = accepted_by(&backend).await;
    let mut second = TcpStream::connect(proxy.address()).await.expect("accepted");
    let mut second_node = accepted_by(&backend).await;

    second_node
        .write_all(b"settings")
        .await
        .expect("the backend writes");

    assert_eq!(read_exactly(&mut second, 8).await, b"settings");
}

#[tokio::test]
async fn a_hold_for_more_streams_than_the_client_opens_releases_nothing() {
    let backend = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port is free");
    let proxy = Proxy::start(vec![backend.local_addr().expect("an address")])
        .await
        .expect("the proxy starts");
    proxy.hold_replies_until_streams_opened(3);
    let mut client = TcpStream::connect(proxy.address()).await.expect("accepted");
    let mut node = accepted_by(&backend).await;
    let two = client_bytes(2);

    client.write_all(&two).await.expect("the relay takes bytes");
    node.write_all(b"settings")
        .await
        .expect("the backend writes");
    until_replies_held(&proxy, 1).await;

    assert_eq!(read_exactly(&mut node, two.len()).await, two);
    assert!(would_block(&client), "a third stream is missing");
}

/// What a future answers on its first poll, which a gate whose bound has ended or whose streams are open
/// answers without waiting for anything.
fn on_first_poll<F: Future>(future: F) -> std::task::Poll<F::Output> {
    let mut future = std::pin::pin!(future);
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    future.as_mut().poll(&mut context)
}

#[test]
fn a_gate_whose_bound_ended_before_the_streams_opened_says_how_many_headers_it_saw() {
    let gate = StreamGate::new(2, Duration::ZERO);
    gate.read(&client_bytes(1));

    let answer = on_first_poll(gate.until_open_before(std::future::ready(())));

    assert_eq!(
        answer,
        std::task::Poll::Ready(Err(GateStalled {
            seen: 1,
            wanted: 2,
            bound: Duration::ZERO,
        }))
    );
}

#[test]
fn a_gate_that_saw_no_header_says_so() {
    let gate = StreamGate::new(3, Duration::ZERO);

    let answer = on_first_poll(gate.until_open_before(std::future::ready(())));

    assert_eq!(
        answer,
        std::task::Poll::Ready(Err(GateStalled {
            seen: 0,
            wanted: 3,
            bound: Duration::ZERO,
        }))
    );
}

#[test]
fn a_stalled_gate_prints_what_it_waited_for_and_how_long() {
    let stalled = GateStalled {
        seen: 1,
        wanted: 2,
        bound: Duration::from_secs(10),
    };

    assert_eq!(
        stalled.to_string(),
        "the relay held the replies of a connection for 10s and saw 1 of the 2 HEADERS frames it waited for"
    );
}

#[test]
fn a_gate_whose_streams_opened_is_open_though_its_bound_has_ended() {
    let gate = StreamGate::new(2, Duration::ZERO);
    gate.read(&client_bytes(2));

    let answer = on_first_poll(gate.until_open_before(std::future::ready(())));

    assert_eq!(answer, std::task::Poll::Ready(Ok(())));
}

#[test]
fn a_gate_that_waits_for_no_stream_is_open() {
    let gate = StreamGate::new(0, Duration::ZERO);

    let answer = on_first_poll(gate.until_open_before(std::future::ready(())));

    assert_eq!(answer, std::task::Poll::Ready(Ok(())));
}

#[test]
fn a_gate_whose_bound_has_not_ended_waits_for_its_streams() {
    let gate = StreamGate::new(2, Duration::ZERO);
    gate.read(&client_bytes(1));

    let answer = on_first_poll(gate.until_open_before(std::future::pending()));

    assert_eq!(answer, std::task::Poll::Pending);
}

#[tokio::test]
async fn a_gate_is_opened_by_the_stream_that_arrives_before_its_bound_ends() {
    let gate = StreamGate::new(2, Duration::ZERO);
    gate.read(&client_bytes(1));

    let (answer, ()) = bounded("the gate opening", GRACE, async {
        tokio::join!(gate.until_open_before(std::future::pending()), async {
            gate.read(&[0, 0, 0, 1, 0, 0, 0, 0, 3]);
        })
    })
    .await
    .expect("the second stream opens the gate");

    assert_eq!(answer, Ok(()));
}

#[tokio::test]
async fn a_relay_whose_bound_ended_records_what_it_saw_and_closes_the_connection() {
    let backend = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port is free");
    let proxy = Proxy::start(vec![backend.local_addr().expect("an address")])
        .await
        .expect("the proxy starts");
    proxy.hold_replies_until_streams_opened_within(2, Duration::ZERO);
    let mut client = TcpStream::connect(proxy.address()).await.expect("accepted");
    let mut node = accepted_by(&backend).await;
    let one_stream = client_bytes(1);
    client
        .write_all(&one_stream)
        .await
        .expect("the relay takes bytes");
    assert_eq!(
        read_exactly(&mut node, one_stream.len()).await,
        one_stream,
        "the relay counted the stream before it forwarded it"
    );

    node.write_all(b"settings")
        .await
        .expect("the backend writes");

    let mut rest = Vec::new();
    let read = bounded(
        "the relay closing the connection",
        GRACE,
        client.read_to_end(&mut rest),
    )
    .await
    .expect("the relay closes the connection")
    .expect("the client reads");
    assert_eq!((read, rest), (0, Vec::new()), "nothing was forwarded");
    assert_eq!(
        proxy.stalls(),
        [
            "the relay held the replies of a connection for 0ns and saw 1 of the 2 HEADERS frames it waited for"
        ]
    );
}

#[tokio::test]
async fn a_cut_after_the_connection_is_relaying_closes_it_whichever_task_ran_first() {
    let proxy = Proxy::start(vec![named_backend("a").await])
        .await
        .expect("the proxy starts");
    let mut stream = TcpStream::connect(proxy.address()).await.expect("accepted");

    bounded("the connection relaying", GRACE, proxy.until_relaying(1))
        .await
        .expect("the proxy relays it");
    proxy.cut_connections();

    let mut buffer = [0_u8; 8];
    let read = bounded("the end of the connection", GRACE, stream.read(&mut buffer))
        .await
        .expect("the cut closes it")
        .expect("a closed connection reads to its end");
    assert_eq!(read, 0);
}

#[tokio::test]
async fn until_relaying_does_not_answer_for_a_connection_that_found_no_backend() {
    use futures_util::FutureExt as _;

    let proxy = Proxy::start(Vec::new()).await.expect("the proxy starts");
    let mut stream = TcpStream::connect(proxy.address()).await.expect("accepted");
    let mut buffer = [0_u8; 8];
    let read = bounded(
        "the proxy giving the connection up",
        GRACE,
        stream.read(&mut buffer),
    )
    .await
    .expect("a proxy without backends closes what it accepted")
    .expect("a closed connection reads to its end");
    assert_eq!(read, 0);

    assert!(proxy.until_relaying(1).now_or_never().is_none());
}

#[tokio::test]
async fn until_relaying_counts_the_connections_that_relay_now_and_not_the_ones_a_cut_closed() {
    use futures_util::FutureExt as _;

    let proxy = Proxy::start(vec![named_backend("a").await])
        .await
        .expect("the proxy starts");
    let mut cut_one = TcpStream::connect(proxy.address()).await.expect("accepted");
    bounded("the connection relaying", GRACE, proxy.until_relaying(1))
        .await
        .expect("the proxy relays it");
    proxy.cut_connections();
    let mut buffer = [0_u8; 8];
    let read = bounded(
        "the end of the cut connection",
        GRACE,
        cut_one.read(&mut buffer),
    )
    .await
    .expect("the cut closes it")
    .expect("a closed connection reads to its end");
    assert_eq!(read, 0);

    assert!(
        proxy.until_relaying(1).now_or_never().is_none(),
        "the connection the cut closed relays no more"
    );
    let _next = TcpStream::connect(proxy.address()).await.expect("accepted");
    bounded(
        "the next connection relaying",
        GRACE,
        proxy.until_relaying(1),
    )
    .await
    .expect("the proxy relays the connection that follows the cut");
}
