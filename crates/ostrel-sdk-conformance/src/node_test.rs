use std::future::Future;
use std::time::Duration;

use bytes::Bytes;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

use super::{ClientEnd, Counters, EndSought, EndState, GoAway, GrpcStatus, Incoming, Node};
use crate::raw_client::RawClient;
use crate::rpc::Rpc;
use crate::scenario::ConnectionMode;

/// The bound after which a wait fails, which decides how long a failure takes to be reported and nothing else.
const GRACE: Duration = Duration::from_secs(60);

async fn within<T>(what: &str, work: impl Future<Output = T>) -> T {
    tokio::time::timeout(GRACE, work)
        .await
        .unwrap_or_else(|_| panic!("{what} did not happen within {GRACE:?}"))
}

async fn node_and_client() -> (Node, RawClient) {
    let node = Node::start().await.unwrap();
    let client = RawClient::connect(&node.grpc_address()).await.unwrap();
    (node, client)
}

#[tokio::test]
async fn an_rpc_a_client_opens_is_accepted_with_its_headers_and_its_connection() {
    let (node, mut client) = node_and_client().await;
    let mut stream = client
        .open(Rpc::Invoke, &[("ostrel-sdk", "ostrel-test/1.2.3")])
        .await
        .unwrap();
    stream.send_message(b"first", false).unwrap();

    let exchange = within("the invoke", node.accept(Rpc::Invoke)).await;

    assert_eq!(exchange.rpc(), Rpc::Invoke);
    assert_eq!(exchange.connection(), 1);
    assert_eq!(exchange.header("ostrel-sdk"), Some("ostrel-test/1.2.3"));
    assert_eq!(
        exchange.header(":path"),
        Some("/ostrel.gateway.v1.Gateway/Invoke")
    );
    assert_eq!(exchange.header("content-type"), Some("application/grpc"));
    assert_eq!(
        within("the first message", exchange.next()).await,
        Incoming::Message(Bytes::from_static(b"first"))
    );
}

#[tokio::test]
async fn rpcs_of_one_kind_are_accepted_in_the_order_they_were_opened() {
    let (node, mut client) = node_and_client().await;
    let mut first = client.open(Rpc::Invoke, &[("x-n", "1")]).await.unwrap();
    first.send_message(b"1", false).unwrap();
    let one = within("the first invoke", node.accept(Rpc::Invoke)).await;
    let mut second = client.open(Rpc::Invoke, &[("x-n", "2")]).await.unwrap();
    second.send_message(b"2", false).unwrap();
    let two = within("the second invoke", node.accept(Rpc::Invoke)).await;
    assert_eq!(
        (one.header("x-n"), two.header("x-n")),
        (Some("1"), Some("2"))
    );
}

#[tokio::test]
async fn an_rpc_is_accepted_only_as_the_kind_it_is() {
    let (node, mut client) = node_and_client().await;
    let mut invoke = client.open(Rpc::Invoke, &[]).await.unwrap();
    invoke.send_message(b"i", false).unwrap();
    let mut attach = client.open(Rpc::Attach, &[]).await.unwrap();
    attach.send_message(b"a", false).unwrap();
    let attached = within("the attach", node.accept(Rpc::Attach)).await;
    assert_eq!(attached.rpc(), Rpc::Attach);
    assert_eq!(
        within("its message", attached.next()).await,
        Incoming::Message(Bytes::from_static(b"a"))
    );
    let invoked = within("the invoke", node.accept(Rpc::Invoke)).await;
    assert_eq!(invoked.rpc(), Rpc::Invoke);
}

#[tokio::test]
async fn the_messages_of_a_client_are_read_in_order_and_its_half_close_after_them() {
    let (node, mut client) = node_and_client().await;
    let mut stream = client.open(Rpc::Session, &[]).await.unwrap();
    stream.send_message(b"one", false).unwrap();
    stream.send_message(b"two", false).unwrap();
    stream.half_close().unwrap();
    let exchange = within("the session", node.accept(Rpc::Session)).await;
    assert_eq!(
        within("one", exchange.next()).await,
        Incoming::Message(Bytes::from_static(b"one"))
    );
    assert_eq!(
        within("two", exchange.next()).await,
        Incoming::Message(Bytes::from_static(b"two"))
    );
    assert_eq!(
        within("the end", exchange.until_ended(EndSought::HalfClose)).await,
        ClientEnd::HalfClose
    );
}

#[tokio::test]
async fn a_message_the_node_sends_reaches_the_client_under_grpc_headers() {
    let (node, mut client) = node_and_client().await;
    let mut stream = client.open(Rpc::Invoke, &[]).await.unwrap();
    stream.send_message(b"hello", false).unwrap();
    let exchange = within("the invoke", node.accept(Rpc::Invoke)).await;

    exchange.send(b"welcome").await.unwrap();

    let head = within("the head", stream.head()).await.unwrap();
    assert_eq!(head.status, 200);
    assert_eq!(
        head.headers.get("content-type").map(String::as_str),
        Some("application/grpc")
    );
    assert_eq!(
        within("the message", stream.next_message()).await.unwrap(),
        Some(Bytes::from_static(b"welcome"))
    );
}

#[tokio::test]
async fn finish_ends_the_stream_with_the_status_and_message_in_trailers() {
    let (node, mut client) = node_and_client().await;
    let mut stream = client.open(Rpc::Invoke, &[]).await.unwrap();
    stream.send_message(b"hello", false).unwrap();
    let exchange = within("the invoke", node.accept(Rpc::Invoke)).await;
    exchange.send(b"one").await.unwrap();

    exchange
        .finish(&GrpcStatus::new(14, "the node is going"))
        .unwrap();

    within("the head", stream.head()).await.unwrap();
    assert_eq!(
        within("one", stream.next_message()).await.unwrap(),
        Some(Bytes::from_static(b"one"))
    );
    assert_eq!(
        within("the end", stream.next_message()).await.unwrap(),
        None
    );
    let trailers = within("the trailers", stream.trailers()).await.unwrap();
    assert_eq!(trailers.get("grpc-status").map(String::as_str), Some("14"));
    assert_eq!(
        trailers.get("grpc-message").map(String::as_str),
        Some("the node is going")
    );
}

#[tokio::test]
async fn finish_before_any_message_is_one_trailers_only_response() {
    let (node, mut client) = node_and_client().await;
    let mut stream = client.open(Rpc::Cancel, &[]).await.unwrap();
    stream.send_message(b"request", true).unwrap();
    let exchange = within("the cancel", node.accept(Rpc::Cancel)).await;

    exchange
        .finish(&GrpcStatus::new(5, "no such call"))
        .unwrap();

    let head = within("the head", stream.head()).await.unwrap();
    assert_eq!(head.status, 200);
    assert_eq!(
        head.headers.get("grpc-status").map(String::as_str),
        Some("5")
    );
    assert_eq!(
        head.headers.get("grpc-message").map(String::as_str),
        Some("no such call")
    );
}

#[tokio::test]
async fn reset_sends_the_reason_the_scenario_names() {
    let (node, mut client) = node_and_client().await;
    let mut stream = client.open(Rpc::Invoke, &[]).await.unwrap();
    stream.send_message(b"hello", false).unwrap();
    let exchange = within("the invoke", node.accept(Rpc::Invoke)).await;

    exchange.reset(h2::Reason::REFUSED_STREAM);

    let refused = within("the head", stream.head()).await.unwrap_err();
    assert!(
        matches!(&refused, crate::raw_client::RawError::H2(error) if error.reason() == Some(h2::Reason::REFUSED_STREAM)),
        "{refused:?}"
    );
}

#[tokio::test]
async fn a_reset_by_the_client_is_read_with_its_code() {
    let (node, mut client) = node_and_client().await;
    let mut stream = client.open(Rpc::Invoke, &[]).await.unwrap();
    stream.send_message(b"hello", false).unwrap();
    let exchange = within("the invoke", node.accept(Rpc::Invoke)).await;
    assert_eq!(
        within("the message", exchange.next()).await,
        Incoming::Message(Bytes::from_static(b"hello"))
    );

    stream.reset(h2::Reason::CANCEL);

    assert_eq!(
        within("the reset", exchange.until_ended(EndSought::Reset)).await,
        ClientEnd::Reset {
            reason: Some(h2::Reason::CANCEL),
            after_half_close: false
        }
    );
}

/// The two frames in separate reads, which is the order the node cannot control: the half-close is waited
/// for before the reset is sent, so the reader has seen it and the race is held open rather than timed.
#[tokio::test]
async fn a_reset_that_follows_a_half_close_is_one_end_that_says_the_half_close_came_first() {
    let (node, mut client) = node_and_client().await;
    let mut stream = client.open(Rpc::Invoke, &[]).await.unwrap();
    stream.send_message(b"hello", true).unwrap();
    let exchange = within("the invoke", node.accept(Rpc::Invoke)).await;
    exchange.send(b"accepted").await.unwrap();
    assert_eq!(
        within("the message", exchange.next()).await,
        Incoming::Message(Bytes::from_static(b"hello"))
    );
    assert_eq!(
        within("the half-close", exchange.until_ended(EndSought::HalfClose)).await,
        ClientEnd::HalfClose
    );

    stream.reset(h2::Reason::CANCEL);

    assert_eq!(
        within("the reset", exchange.until_ended(EndSought::Reset)).await,
        ClientEnd::Reset {
            reason: Some(h2::Reason::CANCEL),
            after_half_close: true
        }
    );
}

/// A reset is the last thing a stream can carry, so a wait for a half-close that will never come ends on it
/// rather than running out the harness's bound.
#[tokio::test]
async fn a_wait_for_a_half_close_on_a_stream_the_client_reset_without_one_ends_on_the_reset() {
    let (node, mut client) = node_and_client().await;
    let mut stream = client.open(Rpc::Invoke, &[]).await.unwrap();
    stream.send_message(b"hello", false).unwrap();
    let exchange = within("the invoke", node.accept(Rpc::Invoke)).await;
    assert_eq!(
        within("the message", exchange.next()).await,
        Incoming::Message(Bytes::from_static(b"hello"))
    );

    stream.reset(h2::Reason::CANCEL);

    assert_eq!(
        within("the end", exchange.until_ended(EndSought::HalfClose)).await,
        ClientEnd::Reset {
            reason: Some(h2::Reason::CANCEL),
            after_half_close: false
        }
    );
}

#[tokio::test]
async fn an_abrupt_go_away_ends_the_client_connection_with_the_code() {
    let (node, mut client) = node_and_client().await;
    let mut stream = client.open(Rpc::Invoke, &[]).await.unwrap();
    stream.send_message(b"hello", false).unwrap();
    let exchange = within("the invoke", node.accept(Rpc::Invoke)).await;

    node.go_away(
        exchange.connection(),
        GoAway::Abrupt(h2::Reason::ENHANCE_YOUR_CALM),
    )
    .unwrap();

    let ended = within("the connection", client.closed()).await.unwrap_err();
    assert!(
        ended.is_go_away() || ended.reason() == Some(h2::Reason::ENHANCE_YOUR_CALM),
        "{ended:?}"
    );
    assert_eq!(ended.reason(), Some(h2::Reason::ENHANCE_YOUR_CALM));
}

#[tokio::test]
async fn a_graceful_go_away_closes_a_connection_with_no_stream_open() {
    let (node, client) = node_and_client().await;
    within(
        "the connection",
        node.until(|counters| counters.connections == 1),
    )
    .await;

    node.go_away(1, GoAway::Graceful).unwrap();

    within("the connection", client.closed()).await.unwrap();
}

#[tokio::test]
async fn a_hang_up_drops_the_connection_and_the_live_count_follows() {
    let (node, client) = node_and_client().await;
    within("the connection", node.until(|counters| counters.live == 1)).await;

    node.hang_up(1).unwrap();

    within("the end", node.until(|counters| counters.live == 0)).await;
    let _closed = within("the client", client.closed()).await;
}

#[tokio::test]
async fn a_go_away_or_a_hang_up_of_a_connection_nobody_made_is_refused() {
    let node = Node::start().await.unwrap();
    assert_eq!(
        node.hang_up(7).unwrap_err().to_string(),
        "the node has seen no connection 7"
    );
    assert_eq!(
        node.go_away(7, GoAway::Graceful).unwrap_err().to_string(),
        "the node has seen no connection 7"
    );
}

#[tokio::test]
async fn a_node_that_refuses_connections_counts_them_and_serves_none() {
    let node = Node::start().await.unwrap();
    node.connections(ConnectionMode::Refuse);

    let client = RawClient::connect(&node.grpc_address()).await.unwrap();
    within("the refusal", node.until(|counters| counters.refused == 1)).await;
    assert!(within("the connection", client.closed()).await.is_err());
    assert_eq!(
        node.counters(),
        Counters {
            connections: 0,
            refused: 1,
            live: 0,
            exchanges: 0
        }
    );

    node.connections(ConnectionMode::Accept);
    let _client = RawClient::connect(&node.grpc_address()).await.unwrap();
    within(
        "the connection",
        node.until(|counters| counters.connections == 1),
    )
    .await;
    assert_eq!(node.counters().refused, 1);
}

#[tokio::test]
async fn each_connection_has_the_number_it_was_made_in_order() {
    let node = Node::start().await.unwrap();
    let mut first = RawClient::connect(&node.grpc_address()).await.unwrap();
    let mut a = first.open(Rpc::Invoke, &[]).await.unwrap();
    a.send_message(b"a", false).unwrap();
    let one = within("first", node.accept(Rpc::Invoke)).await;
    let mut second = RawClient::connect(&node.grpc_address()).await.unwrap();
    let mut b = second.open(Rpc::Invoke, &[]).await.unwrap();
    b.send_message(b"b", false).unwrap();
    let two = within("second", node.accept(Rpc::Invoke)).await;
    assert_eq!((one.connection(), two.connection()), (1, 2));
}

async fn token_request(node: &Node, body: &str) -> (TcpStream, std::sync::Arc<super::Exchange>) {
    let mut tcp = TcpStream::connect(node.token_address()).await.unwrap();
    let request = format!(
        "POST /oauth2/token HTTP/1.1\r\nhost: node\r\nauthorization: Basic abc\r\ncontent-type: application/x-www-form-urlencoded\r\ncontent-length: {}\r\n\r\n{body}",
        body.len()
    );
    tcp.write_all(request.as_bytes()).await.unwrap();
    let exchange = within("the token request", node.accept(Rpc::Token)).await;
    (tcp, exchange)
}

#[tokio::test]
async fn a_token_request_is_read_as_its_form_and_answered_with_the_status_and_body() {
    let node = Node::start().await.unwrap();
    let (mut tcp, exchange) =
        token_request(&node, "grant_type=client_credentials&scope=a%20b+c").await;

    assert_eq!(exchange.header(":method"), Some("POST"));
    assert_eq!(exchange.header(":path"), Some("/oauth2/token"));
    assert_eq!(exchange.header("authorization"), Some("Basic abc"));
    let Incoming::Message(request) = within("the request", exchange.next()).await else {
        panic!("the token request had no body");
    };
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&request).unwrap(),
        serde_json::json!({"form": {"grant_type": "client_credentials", "scope": "a b c"}})
    );
    assert_eq!(exchange.unread(), Vec::new());

    exchange
        .reply_http(200, r#"{"access_token":"t","expires_in":300}"#)
        .unwrap();

    let mut answer = Vec::new();
    let mut chunk = [0_u8; 512];
    while !String::from_utf8_lossy(&answer).contains("expires_in") {
        let read = within("the answer", tcp.read(&mut chunk)).await.unwrap();
        assert_ne!(read, 0, "the node closed before it answered");
        answer.extend_from_slice(&chunk[..read]);
    }
    let answer = String::from_utf8(answer).unwrap();
    assert!(answer.starts_with("HTTP/1.1 200 OK\r\n"), "{answer}");
    assert!(
        answer
            .to_lowercase()
            .contains("content-type: application/json"),
        "{answer}"
    );
    assert!(
        answer.ends_with(r#"{"access_token":"t","expires_in":300}"#),
        "{answer}"
    );
}

#[tokio::test]
async fn a_token_request_with_a_json_body_is_read_as_that_json() {
    let node = Node::start().await.unwrap();
    let mut tcp = TcpStream::connect(node.token_address()).await.unwrap();
    let body = r#"{"a":1}"#;
    tcp.write_all(
        format!(
            "POST /oauth2/token HTTP/1.1\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        )
        .as_bytes(),
    )
    .await
    .unwrap();
    let exchange = within("the token request", node.accept(Rpc::Token)).await;
    let Incoming::Message(request) = within("the request", exchange.next()).await else {
        panic!("the token request had no body");
    };
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&request).unwrap(),
        serde_json::json!({"json": {"a": 1}})
    );
}

#[tokio::test]
async fn what_nobody_accepted_or_read_is_what_the_node_reports_as_unconsumed() {
    let (node, mut client) = node_and_client().await;
    let mut accepted = client.open(Rpc::Invoke, &[]).await.unwrap();
    accepted.send_message(b"read", false).unwrap();
    accepted.send_message(b"unread", false).unwrap();
    let exchange = within("the invoke", node.accept(Rpc::Invoke)).await;
    assert_eq!(
        within("read", exchange.next()).await,
        Incoming::Message(Bytes::from_static(b"read"))
    );
    let mut stray = client.open(Rpc::GetCall, &[]).await.unwrap();
    stray.send_message(b"stray", true).unwrap();
    within(
        "the stray to arrive",
        node.until(|counters| counters.exchanges == 2),
    )
    .await;
    within("the unread to arrive", exchange.until_unread(1)).await;

    assert_eq!(
        exchange.unread(),
        vec![Incoming::Message(Bytes::from_static(b"unread"))]
    );
    let unclaimed: Vec<_> = node.unclaimed().iter().map(|e| e.rpc()).collect();
    assert_eq!(unclaimed, vec![Rpc::GetCall]);
}

#[tokio::test]
async fn what_a_client_ends_after_the_node_is_closing_is_not_recorded() {
    let (node, mut client) = node_and_client().await;
    let mut stream = client.open(Rpc::Invoke, &[]).await.unwrap();
    stream.send_message(b"hello", false).unwrap();
    let exchange = within("the invoke", node.accept(Rpc::Invoke)).await;
    assert_eq!(
        within("the message", exchange.next()).await,
        Incoming::Message(Bytes::from_static(b"hello"))
    );
    node.closing();

    stream.reset(h2::Reason::CANCEL);
    client.close();

    within("the end of the run", node.until_quiet()).await;
    assert_eq!(exchange.unread(), Vec::new());
}

#[tokio::test]
async fn a_half_close_that_arrived_before_the_node_finished_the_stream_is_teardown_not_unread() {
    let (node, mut client) = node_and_client().await;
    let mut stream = client.open(Rpc::Invoke, &[]).await.unwrap();
    stream.send_message(b"hello", true).unwrap();
    let exchange = within("the invoke", node.accept(Rpc::Invoke)).await;
    assert_eq!(
        within("the message", exchange.next()).await,
        Incoming::Message(Bytes::from_static(b"hello"))
    );
    assert_eq!(
        within("the half-close", exchange.until_ended(EndSought::HalfClose)).await,
        ClientEnd::HalfClose
    );

    exchange.last_frame_sent();

    assert_eq!(exchange.unread(), Vec::new());
}

#[tokio::test]
async fn a_frame_that_arrived_is_still_there_once_its_connection_is_gone_and_the_node_is_quiet() {
    let (node, mut client) = node_and_client().await;
    let mut stream = client.open(Rpc::Invoke, &[]).await.unwrap();
    stream.send_message(b"last words", false).unwrap();
    let exchange = within("the invoke", node.accept(Rpc::Invoke)).await;
    within("the frame to arrive", exchange.until_unread(1)).await;
    node.closing();

    node.hang_up(exchange.connection()).unwrap();

    within("the end of the run", node.until_quiet()).await;
    assert_eq!(
        exchange.unread(),
        vec![Incoming::Message(Bytes::from_static(b"last words"))]
    );
}

#[tokio::test]
async fn an_exchange_answered_after_its_request_ended_does_not_keep_the_node_from_being_quiet() {
    let (node, mut client) = node_and_client().await;
    let mut stream = client.open(Rpc::Cancel, &[]).await.unwrap();
    stream.send_message(b"request", true).unwrap();
    let exchange = within("the cancel", node.accept(Rpc::Cancel)).await;
    within("the request", exchange.next()).await;
    exchange.send(b"answer").await.unwrap();
    exchange.finish(&GrpcStatus::new(0, "")).unwrap();
    node.closing();

    client.close();

    within("the end of the run", node.until_quiet()).await;
    drop(stream);
}

#[tokio::test]
async fn the_end_the_node_gives_a_connection_is_not_recorded_as_a_reset_by_the_client() {
    let (node, mut client) = node_and_client().await;
    let mut stream = client.open(Rpc::Invoke, &[]).await.unwrap();
    stream.send_message(b"hello", false).unwrap();
    let exchange = within("the invoke", node.accept(Rpc::Invoke)).await;
    within("the frame", exchange.until_unread(1)).await;

    node.go_away(
        exchange.connection(),
        GoAway::Abrupt(h2::Reason::ENHANCE_YOUR_CALM),
    )
    .unwrap();
    drop(within("the end of the connection", client.closed()).await);

    within("the end of the run", node.until_quiet()).await;
    assert_eq!(
        exchange.unread(),
        vec![Incoming::Message(Bytes::from_static(b"hello"))]
    );
    drop(stream);
}

#[tokio::test]
async fn finishing_an_exchange_the_client_already_reset_is_not_an_error() {
    let (node, mut client) = node_and_client().await;
    let mut stream = client.open(Rpc::Invoke, &[]).await.unwrap();
    stream.send_message(b"hello", false).unwrap();
    let exchange = within("the invoke", node.accept(Rpc::Invoke)).await;
    exchange.send(b"answer").await.unwrap();
    stream.reset(h2::Reason::CANCEL);
    within("the message", exchange.next()).await;
    assert_eq!(
        within("the reset", exchange.until_ended(EndSought::Reset)).await,
        ClientEnd::Reset {
            reason: Some(h2::Reason::CANCEL),
            after_half_close: false
        }
    );

    exchange.finish(&GrpcStatus::new(0, "")).unwrap();
}

#[tokio::test]
async fn an_answered_exchange_whose_client_never_ended_it_does_not_keep_the_node_from_being_quiet()
{
    let (node, mut client) = node_and_client().await;
    let mut stream = client.open(Rpc::Invoke, &[]).await.unwrap();
    stream.send_message(b"hello", false).unwrap();
    let exchange = within("the invoke", node.accept(Rpc::Invoke)).await;
    within("the frame", exchange.until_unread(1)).await;
    exchange.finish(&GrpcStatus::new(14, "gone")).unwrap();
    node.closing();

    client.close();

    within("the end of the run", node.until_quiet()).await;
    drop(stream);
}

#[tokio::test]
async fn what_a_client_ends_after_the_last_frame_of_the_node_is_not_conversation() {
    let (node, mut client) = node_and_client().await;
    let mut stream = client.open(Rpc::Invoke, &[]).await.unwrap();
    stream.send_message(b"hello", false).unwrap();
    let exchange = within("the invoke", node.accept(Rpc::Invoke)).await;
    exchange.send(b"final").await.unwrap();
    exchange.last_frame_sent();

    stream.half_close().unwrap();
    let mut fence = client.open(Rpc::Invoke, &[]).await.unwrap();
    fence.send_message(b"fence", false).unwrap();
    let after = within("the fence", node.accept(Rpc::Invoke)).await;
    within("the fence message", after.until_unread(1)).await;
    node.hang_up(exchange.connection()).unwrap();

    within("the end of the run", node.until_quiet()).await;
    assert_eq!(
        exchange.unread(),
        vec![Incoming::Message(Bytes::from_static(b"hello"))]
    );
    drop((stream, fence));
}

#[tokio::test]
async fn a_reset_the_node_sent_is_not_recorded_as_a_reset_by_the_client() {
    let (node, mut client) = node_and_client().await;
    let mut stream = client.open(Rpc::Invoke, &[]).await.unwrap();
    stream.send_message(b"hello", false).unwrap();
    let exchange = within("the invoke", node.accept(Rpc::Invoke)).await;
    within("the frame", exchange.until_unread(1)).await;

    exchange.reset(h2::Reason::REFUSED_STREAM);
    assert!(within("the answer", stream.head()).await.is_err());
    node.hang_up(exchange.connection()).unwrap();

    within("the end of the run", node.until_quiet()).await;
    assert_eq!(
        exchange.unread(),
        vec![Incoming::Message(Bytes::from_static(b"hello"))]
    );
}

#[tokio::test]
async fn a_node_that_closed_its_listener_is_refused_by_the_operating_system_and_counts_nothing() {
    let node = Node::start().await.unwrap();
    node.connections(ConnectionMode::Closed);
    within("the listener to close", node.until_gateway_closed()).await;

    let error = TcpStream::connect(node.grpc_address()).await.unwrap_err();

    assert_eq!(error.kind(), std::io::ErrorKind::ConnectionRefused);
    assert_eq!(
        node.counters(),
        Counters {
            connections: 0,
            refused: 0,
            live: 0,
            exchanges: 0
        }
    );
}

#[tokio::test]
async fn a_connection_made_before_the_listener_closed_goes_on() {
    let (node, mut client) = node_and_client().await;
    let mut stream = client.open(Rpc::Invoke, &[]).await.unwrap();
    stream.send_message(b"first", false).unwrap();
    let exchange = within("the invoke", node.accept(Rpc::Invoke)).await;

    node.connections(ConnectionMode::Closed);
    within("the listener to close", node.until_gateway_closed()).await;

    assert_eq!(
        within("the message", exchange.next()).await,
        Incoming::Message(Bytes::from_static(b"first"))
    );
}

#[test]
fn the_counters_are_what_a_scenario_matches_a_bound_against() {
    let counters = Counters {
        connections: 3,
        refused: 2,
        live: 1,
        exchanges: 5,
    };
    assert_eq!(
        counters.as_json(),
        serde_json::json!({"connections": 3, "refused": 2, "live": 1, "exchanges": 5})
    );
}

/// A proxy between a client and the node that gathers the frames a test wants the node to read together.
/// It forwards what the client writes frame by frame until it sees the client end its half, then holds that
/// frame and everything after it until the client resets, and writes the lot in one write. The node's
/// connection then reads both frames before its reader runs, which is the interleaving the half-close and the
/// reset race in: on a connection of its own the kernel decides it, and a test that writes both and hopes
/// proves nothing.
struct GatheringProxy {
    address: String,
    holding: tokio::sync::watch::Receiver<bool>,
    work: tokio::task::JoinHandle<()>,
}

/// The HTTP/2 frame types and flags the proxy reads. It parses no further: the nine-byte header carries the
/// length, the type and the flags, which is all the proxy needs to know where a frame ends.
const DATA: u8 = 0x0;
const RST_STREAM: u8 = 0x3;
const END_STREAM: u8 = 0x1;
const FRAME_HEADER: usize = 9;
const PREFACE: usize = 24;

impl GatheringProxy {
    /// A proxy in front of `node_address`, listening on a port of its own.
    async fn before(node_address: &str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let node_address = node_address.to_owned();
        let (held, holding) = tokio::sync::watch::channel(false);
        let work = tokio::spawn(async move {
            let (client, _peer) = listener.accept().await.unwrap();
            let node = TcpStream::connect(&node_address).await.unwrap();
            let (mut from_client, mut to_client) = client.into_split();
            let (mut from_node, mut to_node) = node.into_split();
            tokio::spawn(async move {
                drop(tokio::io::copy(&mut from_node, &mut to_client).await);
            });
            gather(&mut from_client, &mut to_node, &held).await;
        });
        Self {
            address,
            holding,
            work,
        }
    }

    /// Completes once the proxy holds the frame with which the client ended its half, so that a test resets
    /// only when the frame it is to arrive with is on the proxy's side of the wire.
    async fn holds_the_end(&self) {
        let mut holding = self.holding.clone();
        holding
            .wait_for(|holding| *holding)
            .await
            .map(drop)
            .unwrap();
    }
}

impl Drop for GatheringProxy {
    fn drop(&mut self) {
        self.work.abort();
    }
}

/// Forwards what the client writes, holding back the frame that ends its half and what follows it until the
/// reset, which goes out with it in one write.
async fn gather(
    from_client: &mut tokio::net::tcp::OwnedReadHalf,
    to_node: &mut tokio::net::tcp::OwnedWriteHalf,
    held: &tokio::sync::watch::Sender<bool>,
) {
    let mut unparsed: Vec<u8> = Vec::new();
    let mut gathered: Vec<u8> = Vec::new();
    let mut holding = false;
    let mut preface = false;
    let mut chunk = [0_u8; 4096];
    loop {
        let read = match from_client.read(&mut chunk).await {
            Ok(0) | Err(_) => return,
            Ok(read) => read,
        };
        unparsed.extend_from_slice(chunk.get(..read).unwrap_or_default());
        while let Some(frame) = next_frame(&mut unparsed, &mut preface) {
            let kind = frame.get(3).copied();
            let flags = frame.get(4).copied().unwrap_or(0);
            if !holding && kind == Some(DATA) && flags & END_STREAM != 0 {
                holding = true;
            }
            if holding {
                gathered.extend_from_slice(&frame);
                held.send_replace(true);
                if kind == Some(RST_STREAM) {
                    to_node.write_all(&gathered).await.unwrap();
                    gathered.clear();
                    holding = false;
                }
            } else {
                to_node.write_all(&frame).await.unwrap();
            }
        }
    }
}

/// The next whole frame of `unparsed`, or the connection preface before the first of them; nothing while the
/// frame is still arriving.
fn next_frame(unparsed: &mut Vec<u8>, preface: &mut bool) -> Option<Vec<u8>> {
    if !*preface {
        if unparsed.len() < PREFACE {
            return None;
        }
        *preface = true;
        return Some(unparsed.drain(..PREFACE).collect());
    }
    let header = unparsed.get(..FRAME_HEADER)?;
    let length = usize::from(header.first().copied()?) << 16
        | usize::from(header.get(1).copied()?) << 8
        | usize::from(header.get(2).copied()?);
    let whole = FRAME_HEADER.checked_add(length)?;
    if unparsed.len() < whole {
        return None;
    }
    Some(unparsed.drain(..whole).collect())
}

/// The half-close and the reset delivered to the node in one read, which is the ordering the node cannot
/// control and the only one in which the two arms of its reader race. The last frame the client wrote is
/// still the scenario's to read, and the end says the half-close came first.
#[tokio::test]
async fn a_half_close_and_a_reset_the_node_reads_together_are_one_end_that_says_the_half_close_came_first()
 {
    let node = Node::start().await.unwrap();
    let proxy = GatheringProxy::before(&node.grpc_address()).await;
    let mut client = RawClient::connect(&proxy.address).await.unwrap();
    let mut stream = client.open(Rpc::Invoke, &[]).await.unwrap();
    let exchange = within("the invoke", node.accept(Rpc::Invoke)).await;
    exchange.send(b"accepted").await.unwrap();

    stream.send_message(b"hello", true).unwrap();
    within("the proxy to hold the half-close", proxy.holds_the_end()).await;
    stream.reset(h2::Reason::CANCEL);

    assert_eq!(
        within("the end", exchange.until_ended(EndSought::Reset)).await,
        ClientEnd::Reset {
            reason: Some(h2::Reason::CANCEL),
            after_half_close: true
        }
    );
    assert_eq!(
        exchange.unread(),
        vec![Incoming::Message(Bytes::from_static(b"hello"))]
    );
}

/// The end arrives with the frame it followed, so a step that read the frame has the end behind it: the
/// assertion needs no wait, and would be a race if the reader recorded the end after pushing the frame.
#[tokio::test]
async fn the_end_a_client_wrote_with_its_last_frame_is_recorded_before_that_frame_can_be_read() {
    let (node, mut client) = node_and_client().await;
    let mut stream = client.open(Rpc::Invoke, &[]).await.unwrap();
    stream.send_message(b"hello", true).unwrap();
    let exchange = within("the invoke", node.accept(Rpc::Invoke)).await;

    assert_eq!(
        within("the message", exchange.next()).await,
        Incoming::Message(Bytes::from_static(b"hello"))
    );

    assert_eq!(exchange.client_end(), Some(ClientEnd::HalfClose));
    drop(stream);
}

#[tokio::test]
async fn an_end_no_step_read_is_the_scenario_s_to_read() {
    let (node, mut client) = node_and_client().await;
    let mut stream = client.open(Rpc::Invoke, &[]).await.unwrap();
    stream.send_message(b"hello", true).unwrap();
    let exchange = within("the invoke", node.accept(Rpc::Invoke)).await;
    within("the message", exchange.next()).await;

    assert_eq!(exchange.unread_end(), Some(ClientEnd::HalfClose));
    drop(stream);
}

#[tokio::test]
async fn an_end_a_step_read_is_no_longer_the_scenario_s_to_read() {
    let (node, mut client) = node_and_client().await;
    let mut stream = client.open(Rpc::Invoke, &[]).await.unwrap();
    stream.send_message(b"hello", true).unwrap();
    let exchange = within("the invoke", node.accept(Rpc::Invoke)).await;

    within("the half-close", exchange.until_ended(EndSought::HalfClose)).await;

    assert_eq!(exchange.unread_end(), None);
    drop(stream);
}

/// A client that half-closes and then resets wrote two ends, and the step that read the half-close read
/// neither the reset nor the fact that it followed one.
#[test]
fn a_reset_that_follows_a_half_close_a_step_read_is_unread() {
    let mut ended = EndState::default();
    assert_eq!(ended.unread(), None);

    ended.half_closed = true;
    assert_eq!(ended.unread(), Some(ClientEnd::HalfClose));

    ended.taken = Some(ClientEnd::HalfClose);
    assert_eq!(ended.unread(), None);

    ended.reset = Some(Some(h2::Reason::CANCEL));
    assert_eq!(
        ended.unread(),
        Some(ClientEnd::Reset {
            reason: Some(h2::Reason::CANCEL),
            after_half_close: true
        })
    );
}

#[tokio::test]
async fn an_end_on_a_stream_the_node_finished_is_teardown_and_no_step_owes_it_a_read() {
    let (node, mut client) = node_and_client().await;
    let mut stream = client.open(Rpc::Invoke, &[]).await.unwrap();
    stream.send_message(b"hello", true).unwrap();
    let exchange = within("the invoke", node.accept(Rpc::Invoke)).await;
    within("the message", exchange.next()).await;
    assert_eq!(exchange.unread_end(), Some(ClientEnd::HalfClose));

    exchange.finish(&GrpcStatus::new(0, "")).unwrap();

    assert_eq!(exchange.unread_end(), None);
}

#[test]
fn an_end_says_what_it_was_and_whether_a_half_close_came_first() {
    assert_eq!(ClientEnd::HalfClose.to_string(), "half-closed");
    assert_eq!(
        ClientEnd::Reset {
            reason: Some(h2::Reason::CANCEL),
            after_half_close: false
        }
        .to_string(),
        "reset (CANCEL)"
    );
    assert_eq!(
        ClientEnd::Reset {
            reason: Some(h2::Reason::CANCEL),
            after_half_close: true
        }
        .to_string(),
        "half-closed, then reset (CANCEL)"
    );
    assert_eq!(
        ClientEnd::Reset {
            reason: None,
            after_half_close: false
        }
        .to_string(),
        "reset"
    );
}
