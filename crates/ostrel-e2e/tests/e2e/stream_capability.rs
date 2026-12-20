//! What a node reads of the capabilities a client lists, and the protocol its `Hello` names: only `streams` is
//! gated, a streaming op is refused to a caller and a Responder that do not list it, served to those that do,
//! and nothing that exists today needs a capability.

use ostrel_contract_fixtures::billing_contract::{self, Invoices, pb as billing};
use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::descriptors::Contract;
use ostrel_e2e::raw_client::hello;
use ostrel_e2e::wait::GRACE;
use ostrel_e2e::warehouse::{Behaviour, invoice_number};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    ExchangePattern, Executed as WireExecuted, Hello, OutcomeCode as WireCode, Register,
    RejectReason as WireReason, session_client_frame,
};
use prost::Message as _;
use tonic::Code;

use crate::protocol::status_of;
use crate::session::{Answer, open_listing, refusal, register};
use crate::support::{
    BILLING_PACKAGE, Test, accepted_call_id, cluster_serving_contracts, final_of,
    issue_header_frame,
};

pub(crate) const WATCH: &str = "acme.billing.v1.Invoices/Watch";
pub(crate) const UPLOAD: &str = "acme.billing.v1.Invoices/Upload";
pub(crate) const CHAT: &str = "acme.billing.v1.Invoices/Chat";

/// The streaming ops of the scenarios, each with the name of its exchange pattern.
pub(crate) const STREAMING_OPS: [(&str, &str); 3] = [
    (WATCH, "REQUEST_STREAM"),
    (UPLOAD, "STREAM_REQUEST"),
    (CHAT, "CHANNEL"),
];

/// What a caller of this release lists with no `streams`, and with it.
const CALLER_WITHOUT_STREAMS: &str = "attach,cancel_by_key,moved,progress";
pub(crate) const CALLER_WITH_STREAMS: &str = "attach,cancel_by_key,moved,progress,streams";
const RESPONDER_WITHOUT_STREAMS: &[&str] = &["drain_ack", "progress", "resume"];
pub(crate) const RESPONDER_WITH_STREAMS: &[&str] = &["drain_ack", "progress", "resume", "streams"];

/// The billing contract with one op of each streaming exchange pattern beside `Issue`.
pub(crate) fn streaming_billing() -> Result<Contract, Box<dyn std::error::Error>> {
    Ok(Contract::of(billing_contract::DESCRIPTOR_SET)?
        .with_rpc_of_pattern("Invoices", "Watch", ExchangePattern::RequestStream)?
        .with_rpc_of_pattern("Invoices", "Upload", ExchangePattern::StreamRequest)?
        .with_rpc_of_pattern("Invoices", "Chat", ExchangePattern::Channel)?)
}

/// A node serving the orders contract and the billing contract with its streaming ops.
async fn cluster_with_streaming_ops() -> Result<(Cluster, Contract), Box<dyn std::error::Error>> {
    let cluster = cluster_serving_contracts(1).await?;
    let contract = streaming_billing()?;
    let pushed = cluster
        .push_everywhere(0, BILLING_PACKAGE, &contract.descriptor_set)
        .await?;
    assert_eq!(pushed.status, 200, "{:?}", pushed.body);
    Ok((cluster, contract))
}

fn call_of(op: &str) -> ostrel_gateway_proto::ostrel::gateway::v1::InvokeClientFrame {
    ostrel_gateway_proto::ostrel::gateway::v1::InvokeClientFrame {
        frame: Some(
            ostrel_gateway_proto::ostrel::gateway::v1::invoke_client_frame::Frame::Header(
                ostrel_e2e::raw_client::call_header(op, Vec::new()),
            ),
        ),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_caller_that_does_not_list_streams_is_refused_a_streaming_op_and_one_that_lists_it_is_admitted()
-> Test {
    let (cluster, _contract) = cluster_with_streaming_ops().await?;
    let raw = cluster.raw_client(0).await?;

    let mut refusals = Vec::new();
    for (op, _pattern) in STREAMING_OPS {
        let mut call = raw.invoke_listing(CALLER_WITHOUT_STREAMS);
        call.send(call_of(op)).await?;
        let outcome = final_of(&mut call)
            .await?
            .outcome
            .ok_or("the refusal has no outcome")?;
        refusals.push((
            op,
            outcome.code(),
            outcome.executed(),
            outcome.reject_reason(),
            outcome.detail,
        ));
    }
    let mut admitted = Vec::new();
    for (op, _pattern) in STREAMING_OPS {
        let mut call = raw.invoke_listing(CALLER_WITH_STREAMS);
        call.send(call_of(op)).await?;
        accepted_call_id(&mut call).await?;
        let outcome = final_of(&mut call)
            .await?
            .outcome
            .ok_or("the call has no outcome")?;
        admitted.push((op, outcome.code(), outcome.executed(), outcome.detail));
    }

    let expected: Vec<_> = STREAMING_OPS
        .into_iter()
        .map(|(op, pattern)| {
            (
                op,
                WireCode::Rejected,
                WireExecuted::No,
                WireReason::Unsupported,
                format!(
                    "the {pattern} exchange pattern needs the caller to list the streams capability"
                ),
            )
        })
        .collect();
    assert_eq!(refusals, expected);
    assert_eq!(
        admitted,
        STREAMING_OPS
            .into_iter()
            .map(|(op, _pattern)| (op, WireCode::NoResponders, WireExecuted::No, String::new()))
            .collect::<Vec<_>>(),
        "a call of a caller that lists streams is admitted, and ends for want of a Responder"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_unary_call_is_served_whatever_its_caller_lists() -> Test {
    let (cluster, _contract) = cluster_with_streaming_ops().await?;
    let responder = cluster.responder(0, "warehouse", 4)?;
    responder.until_ready(GRACE).await?;
    let raw = cluster.raw_client(0).await?;

    let mut answers = Vec::new();
    for (index, listed) in [
        "",
        "progress",
        CALLER_WITHOUT_STREAMS,
        "attach,broadcast,cancel_by_key,moved,progress,streams",
    ]
    .into_iter()
    .enumerate()
    {
        let order = format!("unary-{index}");
        let mut call = raw.invoke_listing(listed);
        call.send(issue_header_frame(&Behaviour::Answer.order_id(&order)))
            .await?;
        accepted_call_id(&mut call).await?;
        let done = final_of(&mut call).await?;
        let outcome = done.outcome.ok_or("the call ended without an outcome")?;
        answers.push((
            listed,
            outcome.code(),
            outcome.executed(),
            billing::Invoice::decode(done.payload.as_slice())?.number,
            invoice_number(&Behaviour::Answer.order_id(&order)),
        ));
    }

    for (listed, code, executed, number, expected_number) in answers {
        assert_eq!(
            (code, executed, number),
            (WireCode::Ok, WireExecuted::Yes, expected_number),
            "a caller listing {listed:?}"
        );
    }
    Ok(())
}

/// The `Hello` of this release naming `protocol`.
fn hello_naming(protocol: &str) -> ostrel_gateway_proto::ostrel::gateway::v1::SessionClientFrame {
    let mut opening = hello();
    if let Some(session_client_frame::Frame::Hello(Hello {
        protocol: named, ..
    })) = &mut opening.frame
    {
        protocol.clone_into(named);
    }
    opening
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hello_of_another_protocol_than_ostrel_gateway_v1_is_refused_before_the_session_opens()
-> Test {
    let cluster = cluster_serving_contracts(1).await?;
    let raw = cluster.raw_client(0).await?;

    let mut refused = Vec::new();
    for protocol in ["ostrel.gateway.v2", "", "OSTREL.GATEWAY.V1"] {
        let mut session = raw.session();
        session.send(hello_naming(protocol)).await?;
        refused.push(status_of(&mut session).await?);
    }

    assert_eq!(
        refused,
        [
            (
                Code::InvalidArgument,
                "the hello names the protocol \"ostrel.gateway.v2\" and this node serves \"ostrel.gateway.v1\"".to_owned()
            ),
            (
                Code::InvalidArgument,
                "the hello names the protocol \"\" and this node serves \"ostrel.gateway.v1\""
                    .to_owned()
            ),
            (
                Code::InvalidArgument,
                "the hello names the protocol \"OSTREL.GATEWAY.V1\" and this node serves \"ostrel.gateway.v1\"".to_owned()
            ),
        ]
    );
    Ok(())
}

pub(crate) fn registration_of(contract: &Contract, reg_ref: &str, op: &str) -> Register {
    Register {
        reg_ref: reg_ref.to_owned(),
        group: "raw".to_owned(),
        ops: vec![op.to_owned()],
        capacity: 1,
        descriptor_set: contract.descriptor_set.clone(),
        descriptor_hash: contract.content_hash.clone(),
        ..Register::default()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_responder_that_does_not_list_streams_is_refused_the_registration_of_a_streaming_op_and_one_that_lists_it_is_served()
-> Test {
    let (cluster, contract) = cluster_with_streaming_ops().await?;
    let raw = cluster.raw_client(0).await?;

    let mut refusals = Vec::new();
    let mut registered = Vec::new();
    let mut welcomed = Vec::new();
    let (mut without, welcome) = open_listing(&raw, RESPONDER_WITHOUT_STREAMS).await?;
    welcomed.push(welcome.capabilities);
    for (op, _pattern) in STREAMING_OPS {
        let answer = register(&mut without, registration_of(&contract, op, op)).await?;
        refusals.push(refusal(answer)?);
    }
    let (mut with, welcome) = open_listing(&raw, RESPONDER_WITH_STREAMS).await?;
    welcomed.push(welcome.capabilities);
    for (op, _pattern) in STREAMING_OPS {
        let answer = register(&mut with, registration_of(&contract, op, op)).await?;
        registered.push((op, matches!(answer, Answer::Registered(_))));
    }

    let expected: Vec<_> = STREAMING_OPS
        .into_iter()
        .map(|(op, pattern)| {
            (
                op.to_owned(),
                WireReason::Unsupported,
                vec![format!(
                    "{op}: the {pattern} exchange pattern needs the responder to list the streams capability"
                )],
            )
        })
        .collect();
    assert_eq!(refusals, expected);
    assert_eq!(
        registered,
        STREAMING_OPS.map(|(op, _pattern)| (op, true)),
        "a responder that lists streams registers every streaming op"
    );
    assert_eq!(
        welcomed,
        [
            vec![
                "drain_ack".to_owned(),
                "progress".to_owned(),
                "resume".to_owned(),
                "streams".to_owned()
            ],
            vec![
                "drain_ack".to_owned(),
                "progress".to_owned(),
                "resume".to_owned(),
                "streams".to_owned()
            ],
        ],
        "a node lists streams in its Welcome, whatever the Responder listed"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_unary_op_is_registered_whatever_the_responder_lists() -> Test {
    let (cluster, contract) = cluster_with_streaming_ops().await?;
    let raw = cluster.raw_client(0).await?;

    let mut answers = Vec::new();
    for listed in [
        &[][..],
        &["resume"][..],
        RESPONDER_WITHOUT_STREAMS,
        RESPONDER_WITH_STREAMS,
    ] {
        let (mut session, _welcome) = open_listing(&raw, listed).await?;
        let answer = register(
            &mut session,
            registration_of(&contract, "issue", Invoices::ISSUE),
        )
        .await?;
        answers.push((listed.len(), matches!(answer, Answer::Registered(_))));
    }

    assert_eq!(answers, [(0, true), (1, true), (3, true), (4, true)]);
    Ok(())
}
