//! A node told to drain: what it stops doing at once, what it hands over, and when it exits.

use std::time::Duration;

use ostrel_e2e::node_config::Timing;
use ostrel_e2e::proxy::Proxy;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::{Behaviour, invoice_number};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

use crate::support::{
    Test, accepted, cluster_serving_contracts, invoice_of, issue_call, not_ready,
};

const LONG_CALL_TIMEOUT: Duration = ostrel_e2e::wait::CALL_TIMEOUT_NO_DELAY_REACHES;

#[tokio::test(flavor = "multi_thread")]
async fn a_draining_node_stops_being_ready_and_moves_its_caller_to_another_node_which_still_gets_the_result()
-> Test {
    let mut cluster = cluster_serving_contracts(3).await?;
    let in_front_of_caller = Proxy::start(vec![cluster.data_address(0)]).await?;
    let mut responder = cluster.responder(1, "warehouse", 4)?;
    let caller = cluster.client_of(&in_front_of_caller.endpoint()).await?;
    cluster.until_serving(&caller).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("o-drain-1");
    let handle = accepted(&caller, issue_call(&order, LONG_CALL_TIMEOUT)?).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;

    cluster.nodes[0].terminate()?;
    in_front_of_caller.point_at(vec![cluster.data_address(2)]);
    until("the draining node refusing readiness", GRACE, || async {
        not_ready(cluster.nodes[0].ready_status().await)
    })
    .await?;
    responder.release("held").await?;
    let completion = bounded("the result", GRACE * 3, handle.result()).await?;

    assert_eq!(invoice_of(completion)?, invoice_number(&order));
    let drain_timeout = cluster.timing().drain_timeout;
    let exit = cluster.nodes[0]
        .exited_within(drain_timeout + GRACE)
        .await?;
    assert_eq!(exit.code(), Some(0));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_responder_follows_the_go_away_of_a_draining_node_and_its_attempt_ends_ok_not_responder_lost()
-> Test {
    let mut cluster = cluster_serving_contracts(3).await?;
    let in_front_of_responder = Proxy::start(vec![cluster.data_address(1)]).await?;
    let mut responder = cluster.responder_at(&in_front_of_responder.endpoint(), "warehouse", 4)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("o-drain-2");
    let handle = accepted(&caller, issue_call(&order, LONG_CALL_TIMEOUT)?).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;

    cluster.nodes[1].terminate()?;
    in_front_of_responder.point_at(vec![cluster.data_address(2)]);
    responder.release("held").await?;
    let completion = bounded("the result", GRACE * 3, handle.result()).await?;

    assert_eq!(invoice_of(completion)?, invoice_number(&order));
    responder.exactly(&format!("started {order}"), 1).await?;
    let drain_timeout = cluster.timing().drain_timeout;
    let exit = cluster.nodes[1]
        .exited_within(drain_timeout + GRACE)
        .await?;
    assert_eq!(exit.code(), Some(0));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_in_flight_is_unaffected_by_the_drain_of_a_node_that_holds_neither_side_of_it()
-> Test {
    let mut cluster = cluster_serving_contracts(3).await?;
    let mut responder = cluster.responder(1, "warehouse", 4)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("o-drain-3");
    let handle = accepted(&caller, issue_call(&order, LONG_CALL_TIMEOUT)?).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;

    cluster.nodes[2].terminate()?;
    let drain_timeout = cluster.timing().drain_timeout;
    let exit = cluster.nodes[2]
        .exited_within(drain_timeout + GRACE)
        .await?;
    responder.release("held").await?;
    let completion = bounded("the result", GRACE * 3, handle.result()).await?;

    assert_eq!(exit.code(), Some(0));
    assert_eq!(invoice_of(completion)?, invoice_number(&order));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_with_an_idle_connection_that_never_closes_still_drains_and_exits_zero() -> Test {
    let mut cluster = cluster_serving_contracts(3).await?;
    let stuck = TcpStream::connect(cluster.data_address(0)).await?;
    let Timing { drain_timeout, .. } = cluster.timing();

    cluster.nodes[0].terminate()?;
    let exit = cluster.nodes[0]
        .exited_within(drain_timeout + GRACE)
        .await?;

    assert_eq!(exit.code(), Some(0));
    drop(stuck);
    Ok(())
}

const H2_PREFACE: &[u8] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";
const FRAME_HEADERS: u8 = 0x1;
const FRAME_SETTINGS: u8 = 0x4;
const FRAME_PING: u8 = 0x6;
const FLAG_ACK: u8 = 0x1;
const FLAG_END_HEADERS: u8 = 0x4;
const PING_TOKEN: [u8; 8] = *b"drainpng";

fn h2_frame(
    kind: u8,
    flags: u8,
    stream: u32,
    payload: &[u8],
) -> Result<Vec<u8>, std::num::TryFromIntError> {
    let length = u32::try_from(payload.len())?.to_be_bytes();
    let mut bytes = vec![length[1], length[2], length[3], kind, flags];
    bytes.extend_from_slice(&stream.to_be_bytes());
    bytes.extend_from_slice(payload);
    Ok(bytes)
}

async fn next_frame(stream: &mut TcpStream) -> Result<(u8, u8, Vec<u8>), std::io::Error> {
    let mut header = [0_u8; 9];
    stream.read_exact(&mut header).await?;
    let length = u32::from_be_bytes([0, header[0], header[1], header[2]]);
    let mut payload = vec![0_u8; usize::try_from(length).unwrap_or(usize::MAX)];
    stream.read_exact(&mut payload).await?;
    Ok((header[3], header[4], payload))
}

/// An HTTP/2 client that completed the handshake and holds a request open that it never finishes: when it has
/// its answer to a ping sent after the request, the node has read the request.
async fn h2_client_with_an_unfinished_request(
    address: std::net::SocketAddr,
) -> Result<TcpStream, Box<dyn std::error::Error>> {
    let mut stream =
        bounded("the connection opening", GRACE, TcpStream::connect(address)).await??;
    stream.write_all(H2_PREFACE).await?;
    stream
        .write_all(&h2_frame(FRAME_SETTINGS, 0, 0, &[])?)
        .await?;
    let headers = [&[0x83_u8, 0x86, 0x84, 0x01, 0x04][..], b"node"].concat();
    stream
        .write_all(&h2_frame(FRAME_HEADERS, FLAG_END_HEADERS, 1, &headers)?)
        .await?;
    stream
        .write_all(&h2_frame(FRAME_PING, 0, 0, &PING_TOKEN)?)
        .await?;
    bounded("the answer to the ping", GRACE, async {
        loop {
            let (kind, flags, payload) = next_frame(&mut stream).await?;
            if kind == FRAME_PING && flags & FLAG_ACK != 0 && payload == PING_TOKEN {
                return Ok::<(), std::io::Error>(());
            }
        }
    })
    .await??;
    Ok(stream)
}

/// Waits until the node has logged that it cut `connections` connections: the line is the behaviour, so it is
/// read as a condition, and a node that cut another number is reported with what it did log.
async fn until_cut_logged(
    node: &ostrel_e2e::node::Node,
    within: Duration,
    connections: u64,
) -> Test {
    let cut_lines = || -> Vec<serde_json::Value> {
        node.logs
            .lines()
            .iter()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .filter(|line| {
                line.get("msg")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|msg| msg.starts_with("this node cut the connections still open"))
            })
            .collect()
    };
    let found = until("the node logging its cut connections", within, || async {
        let lines = cut_lines();
        (!lines.is_empty()).then_some(lines)
    })
    .await?;
    let counts: Vec<Option<u64>> = found
        .iter()
        .map(|line| line.get("cut").and_then(serde_json::Value::as_u64))
        .collect();
    assert_eq!(counts, vec![Some(connections)], "{found:?}");
    Ok(())
}

/// Reads `stuck` to its end: the node closed the connection. Frames the node still sends (its `GOAWAY`) are read
/// past.
async fn until_closed_by_the_node(stuck: &mut TcpStream) -> Test {
    bounded("the node closing the connection", GRACE, async {
        loop {
            if let Err(closed) = next_frame(stuck).await {
                return closed.kind();
            }
        }
    })
    .await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_that_completed_the_http2_handshake_and_ignores_the_go_away_is_cut_at_the_drain_timeout_and_the_node_exits_zero()
-> Test {
    let mut cluster = cluster_serving_contracts(3).await?;
    let mut stuck = h2_client_with_an_unfinished_request(cluster.data_address(0)).await?;
    let Timing {
        drain_timeout,
        shutdown_grace,
        ..
    } = cluster.timing();

    cluster.nodes[0].terminate()?;
    until_cut_logged(&cluster.nodes[0], drain_timeout + GRACE, 1).await?;
    until_closed_by_the_node(&mut stuck).await?;
    let exit = cluster.nodes[0]
        .exited_within(drain_timeout + shutdown_grace + GRACE)
        .await?;

    assert_eq!(exit.code(), Some(0));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_that_completed_the_http2_handshake_on_the_control_port_and_ignores_the_go_away_is_cut_at_the_drain_timeout_and_the_node_exits_zero()
-> Test {
    let mut cluster = cluster_serving_contracts(3).await?;
    let control = cluster.nodes[0]
        .control_url()
        .replace("http://", "")
        .parse()?;
    let mut stuck = h2_client_with_an_unfinished_request(control).await?;
    let Timing {
        drain_timeout,
        shutdown_grace,
        ..
    } = cluster.timing();

    cluster.nodes[0].terminate()?;
    until_cut_logged(&cluster.nodes[0], drain_timeout + GRACE, 1).await?;
    until_closed_by_the_node(&mut stuck).await?;
    let exit = cluster.nodes[0]
        .exited_within(drain_timeout + shutdown_grace + GRACE)
        .await?;

    assert_eq!(exit.code(), Some(0));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_on_the_ops_port_that_never_ends_does_not_keep_the_node_from_exiting_zero() -> Test
{
    let mut cluster = cluster_serving_contracts(3).await?;
    let ops = cluster.nodes[0].ops_url().replace("http://", "").parse()?;
    let stuck = h2_client_with_an_unfinished_request(ops).await?;
    let Timing {
        drain_timeout,
        shutdown_grace,
        ..
    } = cluster.timing();

    cluster.nodes[0].terminate()?;
    let exit = cluster.nodes[0]
        .exited_within(drain_timeout + shutdown_grace + GRACE)
        .await?;

    assert_eq!(exit.code(), Some(0));
    drop(stuck);
    Ok(())
}
