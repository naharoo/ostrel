//! A streaming call is admitted and its invocation reaches a Responder that lists `streams`, with the limits of
//! its stream, the grant of the channel the Responder writes and the first item the caller sent. Items, credits
//! and the ends of a stream are not served by this stage, so no scenario here completes a stream.

use ostrel_contract_fixtures::billing_contract::{self, Invoices};
use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::descriptors::Contract;
use ostrel_e2e::raw_client::{RawClient, call_header};
use ostrel_gateway_proto::ostrel::StreamOptions;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    CallHeader, ExchangePattern, Invocation, InvokeClientFrame, Register, StreamLimits,
    invoke_client_frame, session_server_frame,
};
use prost::Message as _;

use crate::session::{Answer, Session, grant_credits, next_frame, open_listing, register};
use crate::stream_capability::{
    CALLER_WITH_STREAMS, CHAT, RESPONDER_WITH_STREAMS, UPLOAD, WATCH, streaming_billing,
};
use crate::support::{BILLING_PACKAGE, Test, accepted_call_id, cluster_serving_contracts};

pub(crate) const WINDOW_ITEMS: u32 = 4;
pub(crate) const WINDOW_BYTES: u64 = 1024;
const MAX_ITEM_BYTES: u64 = 64;
const MAX_ITEMS: u64 = 9;

/// How many invocations one registration of a scenario can hold.
const CAPACITY: u32 = 8;

fn limits() -> StreamLimits {
    StreamLimits {
        window_items: WINDOW_ITEMS,
        window_bytes: WINDOW_BYTES,
        max_item_bytes: MAX_ITEM_BYTES,
        max_items: MAX_ITEMS,
    }
}

pub(crate) fn windowed(options: &mut ostrel_gateway_proto::ostrel::OpOptions) {
    options.stream = Some(StreamOptions {
        window_items: Some(WINDOW_ITEMS),
        window_bytes: Some(WINDOW_BYTES),
        max_item_bytes: Some(MAX_ITEM_BYTES),
        max_items: Some(MAX_ITEMS),
        ..StreamOptions::default()
    });
}

/// A node serving the billing contract with one op of each streaming exchange pattern, each with the same
/// windows and limits.
async fn cluster_with_windowed_streaming_ops()
-> Result<(Cluster, Contract), Box<dyn std::error::Error>> {
    let cluster = cluster_serving_contracts(1).await?;
    let contract = streaming_billing()?
        .with_op_options("Invoices", "Watch", windowed)?
        .with_op_options("Invoices", "Upload", windowed)?
        .with_op_options("Invoices", "Chat", windowed)?;
    let pushed = cluster
        .push_everywhere(0, BILLING_PACKAGE, &contract.descriptor_set)
        .await?;
    assert_eq!(pushed.status, 200, "{:?}", pushed.body);
    Ok((cluster, contract))
}

/// An encoded request, which is also an item of the streaming ops: they take the types `Issue` takes.
pub(crate) fn item(order_id: &str) -> Vec<u8> {
    billing_contract::pb::IssueRequest {
        order_id: order_id.to_owned(),
    }
    .encode_to_vec()
}

pub(crate) fn header_frame(header: CallHeader) -> InvokeClientFrame {
    InvokeClientFrame {
        frame: Some(invoke_client_frame::Frame::Header(header)),
    }
}

/// A Session that lists `streams` and holds a registration of `op` with room for `CAPACITY` invocations,
/// every one of them granted.
pub(crate) async fn serving(
    raw: &RawClient,
    contract: &Contract,
    op: &str,
) -> Result<Session, Box<dyn std::error::Error>> {
    let (mut session, _welcome) = open_listing(raw, RESPONDER_WITH_STREAMS).await?;
    let registration = Register {
        reg_ref: op.to_owned(),
        group: "raw".to_owned(),
        ops: vec![op.to_owned()],
        capacity: CAPACITY,
        descriptor_set: contract.descriptor_set.clone(),
        descriptor_hash: contract.content_hash.clone(),
        ..Register::default()
    };
    let Answer::Registered(registered) = register(&mut session, registration).await? else {
        return Err(format!("the registration of {op} was refused").into());
    };
    grant_credits(&mut session, &registered.reg_id, CAPACITY).await?;
    Ok(session)
}

/// The invocation the Session is sent next.
pub(crate) async fn invocation_of(
    session: &mut Session,
) -> Result<Invocation, Box<dyn std::error::Error>> {
    let frame = next_frame(session).await?;
    let session_server_frame::Frame::Invocation(invocation) = frame else {
        return Err(format!("the session was sent {frame:?}, not an invocation").into());
    };
    Ok(invocation)
}

/// What a Responder reads of a streaming invocation that the scenarios pin.
type Told = (
    ExchangePattern,
    Option<Vec<u8>>,
    u32,
    u64,
    Option<StreamLimits>,
);

fn told(invocation: Invocation) -> Told {
    (
        invocation.exchange_pattern(),
        invocation.payload,
        invocation.initial_credits,
        invocation.initial_credit_bytes,
        invocation.stream,
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_responder_is_sent_the_stream_of_each_pattern_with_its_limits_its_grant_and_its_first_item()
-> Test {
    let (cluster, contract) = cluster_with_windowed_streaming_ops().await?;
    let raw = cluster.raw_client(0).await?;

    let mut told_of = Vec::new();
    let mut calls = Vec::new();
    for op in [WATCH, UPLOAD, CHAT] {
        let mut session = serving(&raw, &contract, op).await?;
        let mut call = raw.invoke_listing(CALLER_WITH_STREAMS);
        let mut header = call_header(op, item(op));
        header.initial_credits = 2;
        header.initial_credit_bytes = 100;
        call.send(header_frame(header)).await?;
        let call_id = accepted_call_id(&mut call).await?;
        let invocation = invocation_of(&mut session).await?;
        assert_eq!(
            invocation
                .r#ref
                .as_ref()
                .map(|attempt| attempt.call_id.clone()),
            Some(call_id.to_string()),
            "{op}: the invocation is of the call that was accepted"
        );
        told_of.push((op, told(invocation)));
        calls.push((call, session));
    }

    assert_eq!(
        told_of,
        [
            (
                WATCH,
                (
                    ExchangePattern::RequestStream,
                    Some(item(WATCH)),
                    2,
                    100,
                    Some(limits())
                )
            ),
            (
                UPLOAD,
                (
                    ExchangePattern::StreamRequest,
                    Some(item(UPLOAD)),
                    0,
                    0,
                    Some(limits())
                )
            ),
            (
                CHAT,
                (
                    ExchangePattern::Channel,
                    Some(item(CHAT)),
                    2,
                    100,
                    Some(limits())
                )
            ),
        ]
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_grant_of_the_channel_a_responder_writes_is_what_the_caller_can_hold_lowered_to_the_window()
-> Test {
    let (cluster, contract) = cluster_with_windowed_streaming_ops().await?;
    let raw = cluster.raw_client(0).await?;
    let mut session = serving(&raw, &contract, WATCH).await?;
    let cases: [(&str, u32, u64, u32, u64); 6] = [
        ("none stated", 0, 0, WINDOW_ITEMS, WINDOW_BYTES),
        ("below the window", 2, 100, 2, 100),
        (
            "at the window",
            WINDOW_ITEMS,
            WINDOW_BYTES,
            WINDOW_ITEMS,
            WINDOW_BYTES,
        ),
        (
            "above the window",
            1000,
            1_000_000,
            WINDOW_ITEMS,
            WINDOW_BYTES,
        ),
        ("items below, bytes unstated", 2, 0, 2, WINDOW_BYTES),
        ("items unstated, bytes below", 0, 100, WINDOW_ITEMS, 100),
    ];

    let mut granted = Vec::new();
    let mut calls = Vec::new();
    for (name, items, bytes, _, _) in cases {
        let mut call = raw.invoke_listing(CALLER_WITH_STREAMS);
        let mut header = call_header(WATCH, item(name));
        header.initial_credits = items;
        header.initial_credit_bytes = bytes;
        call.send(header_frame(header)).await?;
        accepted_call_id(&mut call).await?;
        let invocation = invocation_of(&mut session).await?;
        granted.push((
            name,
            invocation.initial_credits,
            invocation.initial_credit_bytes,
        ));
        calls.push(call);
    }

    let expected: Vec<_> = cases
        .iter()
        .map(|(name, _, _, items, bytes)| (*name, *items, *bytes))
        .collect();
    assert_eq!(granted, expected);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_header_without_a_payload_leaves_item_one_to_the_first_item_frame() -> Test {
    let (cluster, contract) = cluster_with_windowed_streaming_ops().await?;
    let raw = cluster.raw_client(0).await?;

    let mut told_of = Vec::new();
    let mut calls = Vec::new();
    for op in [UPLOAD, CHAT] {
        let mut session = serving(&raw, &contract, op).await?;
        let mut call = raw.invoke_listing(CALLER_WITH_STREAMS);
        let mut header = call_header(op, Vec::new());
        header.payload = None;
        call.send(header_frame(header)).await?;
        accepted_call_id(&mut call).await?;
        told_of.push((op, told(invocation_of(&mut session).await?)));
        calls.push((call, session));
    }

    assert_eq!(
        told_of,
        [
            (
                UPLOAD,
                (ExchangePattern::StreamRequest, None, 0, 0, Some(limits()))
            ),
            (
                CHAT,
                (
                    ExchangePattern::Channel,
                    None,
                    WINDOW_ITEMS,
                    WINDOW_BYTES,
                    Some(limits())
                )
            ),
        ]
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_empty_first_item_is_an_item_and_is_sent_as_an_empty_payload() -> Test {
    let (cluster, contract) = cluster_with_windowed_streaming_ops().await?;
    let raw = cluster.raw_client(0).await?;
    let mut session = serving(&raw, &contract, CHAT).await?;
    let mut call = raw.invoke_listing(CALLER_WITH_STREAMS);
    call.send(header_frame(call_header(CHAT, Vec::new())))
        .await?;
    accepted_call_id(&mut call).await?;

    let invocation = invocation_of(&mut session).await?;

    assert_eq!(invocation.payload, Some(Vec::new()));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_unary_call_is_sent_with_no_stream_beside_the_streaming_ones() -> Test {
    let (cluster, contract) = cluster_with_windowed_streaming_ops().await?;
    let raw = cluster.raw_client(0).await?;
    let (mut session, _welcome) = open_listing(&raw, RESPONDER_WITH_STREAMS).await?;
    let registration = Register {
        reg_ref: "issue".to_owned(),
        group: "raw".to_owned(),
        ops: vec![Invoices::ISSUE.to_owned()],
        capacity: 1,
        descriptor_set: contract.descriptor_set.clone(),
        descriptor_hash: contract.content_hash.clone(),
        ..Register::default()
    };
    let Answer::Registered(registered) = register(&mut session, registration).await? else {
        return Err("the registration of Issue was refused".into());
    };
    grant_credits(&mut session, &registered.reg_id, 1).await?;
    let mut call = raw.invoke_listing(CALLER_WITH_STREAMS);
    let mut header = call_header(Invoices::ISSUE, item("unary"));
    header.initial_credits = 3;
    call.send(header_frame(header)).await?;
    accepted_call_id(&mut call).await?;

    let invocation = invocation_of(&mut session).await?;

    assert_eq!(
        (
            invocation.payload.clone(),
            invocation.initial_credits,
            invocation.initial_credit_bytes,
            invocation.stream
        ),
        (Some(item("unary")), 0, 0, None)
    );
    Ok(())
}
