//! A node told to drain: what it stops doing at once, what it hands over, and when it exits.

use std::time::Duration;

use ostrel_e2e::node_config::Timing;
use ostrel_e2e::proxy::Proxy;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::{Behaviour, invoice_number};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

use ostrel_contract_fixtures::example_contract::pb::CreateOrderResponse;
use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::responder_process::ResponderProcess;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::OutcomeCode as WireCode;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    InvokeClientFrame, InvokeServerFrame, invoke_server_frame,
};
use ostrel_sdk::Completion;
use prost::Message as _;

use crate::support::{
    Test, accepted, accepted_call_id, attach_header_frame, cluster_serving_contracts, cluster_with,
    create_call, create_header_frame, final_of, invoice_of, issue_call, not_ready,
};

const LONG_CALL_TIMEOUT: Duration = ostrel_e2e::wait::CALL_TIMEOUT_NO_DELAY_REACHES;

#[tokio::test(flavor = "multi_thread")]
async fn a_draining_node_stops_being_ready_and_moves_its_caller_to_another_node_which_still_gets_the_result()
-> Test {
    let mut cluster = cluster_serving_contracts(3).await?;
    let in_front_of_caller = Proxy::start(vec![cluster.data_address(0)]).await?;
    let mut responder = cluster.responder(1, "warehouse", 4)?;
    let caller = cluster.client_of(&in_front_of_caller.endpoint()).await?;
    responder.until_ready(GRACE).await?;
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
    responder.until_ready(GRACE).await?;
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
    responder.until_ready(GRACE).await?;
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

#[tokio::test(flavor = "multi_thread")]
async fn a_client_that_completed_the_http2_handshake_and_ignores_the_shutdown_ping_is_reported_cut_once_and_the_node_exits_zero()
-> Test {
    let mut cluster = cluster_serving_contracts(3).await?;
    let stuck = h2_client_with_an_unfinished_request(cluster.data_address(0)).await?;
    let Timing {
        drain_timeout,
        shutdown_grace,
        ..
    } = cluster.timing();

    cluster.nodes[0].terminate()?;
    until_cut_logged(&cluster.nodes[0], drain_timeout + GRACE, 1).await?;
    let exit = cluster.nodes[0]
        .exited_within(drain_timeout + shutdown_grace + GRACE)
        .await?;

    assert_eq!(exit.code(), Some(0));
    drop(stuck);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_that_completed_the_http2_handshake_on_the_control_port_and_ignores_the_shutdown_ping_is_reported_cut_once_and_the_node_exits_zero()
-> Test {
    let mut cluster = cluster_serving_contracts(3).await?;
    let control = cluster.nodes[0]
        .control_url()
        .replace("http://", "")
        .parse()?;
    let stuck = h2_client_with_an_unfinished_request(control).await?;
    let Timing {
        drain_timeout,
        shutdown_grace,
        ..
    } = cluster.timing();

    cluster.nodes[0].terminate()?;
    until_cut_logged(&cluster.nodes[0], drain_timeout + GRACE, 1).await?;
    let exit = cluster.nodes[0]
        .exited_within(drain_timeout + shutdown_grace + GRACE)
        .await?;

    assert_eq!(exit.code(), Some(0));
    drop(stuck);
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

/// A drain timeout that no real wait of the scenario reaches, which runs on real time while the scenario's waits
/// are bounded by `GRACE` each.
const DRAIN_TIMEOUT_NO_WAIT_REACHES: Duration = Duration::from_hours(1);

/// The mutation that fails it: the drain stops the lease heartbeat, so the node's lease lapses and is never
/// renewed again while a connection holds the drain open past it.
#[tokio::test(flavor = "multi_thread")]
async fn a_node_whose_drain_outlasts_its_lease_is_alive_to_the_cluster_after_the_clock_has_passed_the_lease()
-> Test {
    let mut options =
        crate::support::with_tokens_out_of_reach_of_the_clock(crate::support::on_a_manual_clock(2));
    options.timing.drain_timeout = DRAIN_TIMEOUT_NO_WAIT_REACHES;
    let cluster = cluster_with(options).await?;
    let id_of =
        |text: String| ostrel_e2e::node_records::node_id_of(&text).ok_or("a scrape names no node");
    let draining_id = id_of(cluster.nodes[0].metrics().await?)?;
    let stuck = h2_client_with_an_unfinished_request(cluster.data_address(0)).await?;
    cluster.nodes[0].terminate()?;
    until("the node refusing readiness", GRACE, || async {
        not_ready(cluster.nodes[0].ready_status().await)
    })
    .await?;

    cluster
        .move_clock(cluster.timing().lease_ttl + Duration::from_secs(1))
        .await?;
    let listed = until(
        "the draining node alive in the list of the other node",
        GRACE,
        || async {
            let nodes = cluster.admin_get(1, "/nodes").await.ok()?;
            nodes.body["items"]
                .as_array()?
                .iter()
                .find(|node| node["nodeId"] == draining_id.as_str() && node["health"] == "alive")
                .map(|node| node["draining"].clone())
        },
    )
    .await?;

    assert_eq!(listed, serde_json::Value::Bool(true));
    assert!(
        cluster.nodes[0].pid().is_some(),
        "the drain is still held open by the connection, which is the point of the scenario"
    );
    drop(stuck);
    Ok(())
}

const FRAME_DATA: u8 = 0x0;
const INVOKE_PATH: &str = "/ostrel.gateway.v1.Gateway/Invoke";
const CAPABILITIES: &str = "attach,broadcast,cancel_by_key,moved,progress";

fn hpack_string(text: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut length = text.len();
    if length < 127 {
        bytes.push(u8::try_from(length).unwrap_or(0));
    } else {
        bytes.push(0x7f);
        length -= 127;
        while length >= 128 {
            bytes.push(u8::try_from(length % 128).unwrap_or(0) | 0x80);
            length /= 128;
        }
        bytes.push(u8::try_from(length).unwrap_or(0));
    }
    bytes.extend_from_slice(text.as_bytes());
    bytes
}

/// The header block of an `Invoke` rpc: every field written literally, without indexing.
fn invoke_headers(token: &str) -> Vec<u8> {
    let mut block = vec![0x83, 0x86];
    for (name_index, value) in [(0x04_u8, INVOKE_PATH.to_owned()), (0x01, "node".to_owned())] {
        block.push(name_index);
        block.extend(hpack_string(&value));
    }
    for (name_index, value) in [
        ([0x0f_u8, 0x10], "application/grpc".to_owned()),
        ([0x0f, 0x08], format!("Bearer {token}")),
    ] {
        block.extend(name_index);
        block.extend(hpack_string(&value));
    }
    for (name, value) in [
        ("te", "trailers".to_owned()),
        (
            "ostrel-sdk",
            format!("{}/{}", ostrel_sdk::SDK_NAME, ostrel_sdk::SDK_VERSION),
        ),
        ("ostrel-capabilities", CAPABILITIES.to_owned()),
    ] {
        block.push(0x00);
        block.extend(hpack_string(name));
        block.extend(hpack_string(&value));
    }
    block
}

/// The next frame of the call's stream that the node wrote, skipping the frames of the connection.
async fn next_call_frame(
    stream: &mut TcpStream,
) -> Result<invoke_server_frame::Frame, Box<dyn std::error::Error>> {
    loop {
        let (kind, _flags, payload) = next_frame(stream).await?;
        if kind != FRAME_DATA {
            continue;
        }
        let message = payload
            .get(5..)
            .ok_or("a data frame shorter than a message prefix")?;
        let frame = InvokeServerFrame::decode(message)?
            .frame
            .ok_or("an empty frame")?;
        if !matches!(frame, invoke_server_frame::Frame::Keepalive(_)) {
            return Ok(frame);
        }
    }
}

/// A caller that speaks HTTP/2 by hand: it starts the call of `first`, reads the call's id from its `Accepted`,
/// and from then on never answers a ping of the node, so that only the node's cut can end its connection.
async fn caller_that_ignores_the_shutdown(
    address: std::net::SocketAddr,
    token: &str,
    first: &InvokeClientFrame,
) -> Result<(TcpStream, CallId), Box<dyn std::error::Error>> {
    let mut stream =
        bounded("the connection opening", GRACE, TcpStream::connect(address)).await??;
    stream.write_all(H2_PREFACE).await?;
    stream
        .write_all(&h2_frame(FRAME_SETTINGS, 0, 0, &[])?)
        .await?;
    stream
        .write_all(&h2_frame(
            FRAME_HEADERS,
            FLAG_END_HEADERS,
            1,
            &invoke_headers(token),
        )?)
        .await?;
    let message = first.encode_to_vec();
    let mut data = vec![0_u8];
    data.extend(u32::try_from(message.len())?.to_be_bytes());
    data.extend(message);
    stream
        .write_all(&h2_frame(FRAME_DATA, 0, 1, &data)?)
        .await?;
    let call_id = bounded("the call being accepted", GRACE, async {
        let first = next_call_frame(&mut stream).await?;
        let invoke_server_frame::Frame::Accepted(accepted) = first else {
            return Err(format!("the stream answered {first:?} before Accepted").into());
        };
        Ok::<CallId, Box<dyn std::error::Error>>(accepted.call_id.parse()?)
    })
    .await??;
    Ok((stream, call_id))
}

/// What a call in flight on a connection the node cut leaves behind.
struct CutInFlight {
    call_id: CallId,
    responder: ResponderProcess,
    /// The caller's connection, which it keeps until the end of the scenario.
    caller: TcpStream,
}

/// A keyed call held at a responder of node 1, started by a caller of node 0 that answers no ping of the node:
/// node 0 is told to drain, tells the call's stream it moved, and cuts the connection when its drain timeout
/// ran out. Returns once the node has logged the cut, with the responder's handler still held.
async fn call_in_flight_when_its_connection_is_cut(
    cluster: &mut Cluster,
    order: &str,
) -> Result<CutInFlight, Box<dyn std::error::Error>> {
    let responder = cluster.responder(1, "warehouse", 4)?;
    responder.until_ready(GRACE).await?;
    let token = cluster.raw_client(0).await?.token().to_owned();
    let (mut caller, call_id) = caller_that_ignores_the_shutdown(
        cluster.data_address(0),
        &token,
        &create_header_frame(order),
    )
    .await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    let drain_timeout = cluster.timing().drain_timeout;

    cluster.node(0).terminate()?;
    let told = bounded(
        "the node telling the call it moved",
        GRACE,
        next_call_frame(&mut caller),
    )
    .await??;
    assert!(
        matches!(told, invoke_server_frame::Frame::Moved(_)),
        "{told:?}"
    );
    until_cut_logged(cluster.node(0), drain_timeout + GRACE, 1).await?;
    Ok(CutInFlight {
        call_id,
        responder,
        caller,
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_keyed_call_in_flight_on_a_connection_the_node_cut_is_neither_lost_nor_run_twice_for_the_caller_that_repeats_its_key()
-> Test {
    let mut cluster = cluster_serving_contracts(3).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("o-cut-key");
    let CutInFlight {
        call_id,
        mut responder,
        caller,
    } = call_in_flight_when_its_connection_is_cut(&mut cluster, &order).await?;

    let again = cluster.client(2).await?;
    let handle = accepted(&again, create_call(&order, LONG_CALL_TIMEOUT)?).await?;
    assert_eq!(
        handle.call_id(),
        call_id,
        "the repeated key joined the call the cut left running, not a second call"
    );
    responder.release("held").await?;
    let completion = bounded("the result", GRACE * 3, handle.result()).await?;

    let Completion::Response(payload) = completion else {
        return Err(format!("the call was expected to answer, and ended {completion:?}").into());
    };
    let created = CreateOrderResponse::decode(payload.as_slice())?;
    assert_eq!(created.order_id, order);
    responder.exactly(&format!("started {order}"), 1).await?;
    drop(caller);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_in_flight_on_a_connection_the_node_cut_is_neither_lost_nor_run_twice_for_the_caller_that_attaches_by_its_id()
-> Test {
    let mut cluster = cluster_serving_contracts(3).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("o-cut-attach");
    let CutInFlight {
        call_id,
        mut responder,
        caller,
    } = call_in_flight_when_its_connection_is_cut(&mut cluster, &order).await?;

    let raw = cluster.raw_client(2).await?;
    let mut attaching = raw.attach();
    attaching.send(attach_header_frame(call_id)).await?;
    let joined = accepted_call_id(&mut attaching).await?;
    responder.release("held").await?;
    let done = final_of(&mut attaching).await?;

    assert_eq!(joined, call_id);
    let outcome = done.outcome.ok_or("the final frame has no outcome")?;
    assert_eq!(
        (outcome.code(), outcome.attempts, outcome.call_id.as_str()),
        (WireCode::Ok, 1, call_id.to_string().as_str())
    );
    responder.exactly(&format!("started {order}"), 1).await?;
    drop(caller);
    Ok(())
}
