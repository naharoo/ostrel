use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use ostrel_auth::cel::{AttributeValue, ClientIdentity};
use ostrel_core::admission::AdmittedCall;
use ostrel_core::admission::caller::Caller;
use ostrel_core::admission::rejection::{AdmissionError, Rejection};
use ostrel_core::attachments::{Attachment, CallRefused, Finished, Polled, Waiting};
use ostrel_core::cancellation::CallRole;
use ostrel_core::capabilities::StreamsCapability;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    CallHeader, CancelCall, Credits, Detach, InvokeClientFrame, InvokeServerFrame, Item,
    OutcomeCode, RejectReason, TraceContext, invoke_client_frame, invoke_server_frame::Frame,
};
use tonic::Code;
use tonic::metadata::MetadataMap;

use super::*;
use crate::gateway::frame_stream::{FrameSink, FrameStream, frame_channel, next_frame};
use crate::gateway::frames::{accepted, branch_frame, final_outcome};
use crate::gateway::test_support::{
    CLIENT, FakeNode, USER, access_token, admitted_call, authenticated_client,
    authentication_trusting_users, authentication_trusting_users_with_no_subject, cancel_stopping,
    capturing_logs, conversation_ended, listener, node_id, ok_outcome, public_authentication,
    until_the_stream_ends,
};

/// One `Invoke`: the client frames the test sends, and what the conversation answered.
struct Invoke {
    client: FrameSink<InvokeClientFrame>,
    server: Result<FrameStream<InvokeServerFrame>, Status>,
}

async fn invoke(node: &FakeNode, first: InvokeClientFrame) -> Invoke {
    invoke_sending(node, first, BranchFrames::Declined).await
}

async fn invoke_sending(
    node: &FakeNode,
    first: InvokeClientFrame,
    branches: BranchFrames,
) -> Invoke {
    invoke_listing(node, first, branches, ProgressFrames::Declined).await
}

/// A call whose caller lists, or not, the capabilities that make it a frame per branch and its progress.
async fn invoke_listing(
    node: &FakeNode,
    first: InvokeClientFrame,
    branches: BranchFrames,
    progress: ProgressFrames,
) -> Invoke {
    invoke_listing_streams(
        node,
        first,
        (branches, progress),
        StreamsCapability::NotListed,
    )
    .await
}

/// A call whose caller lists, or not, the `streams` capability too.
async fn invoke_listing_streams(
    node: &FakeNode,
    first: InvokeClientFrame,
    (branches, progress): (BranchFrames, ProgressFrames),
    streams: StreamsCapability,
) -> Invoke {
    let (client, frames) = frame_channel::<InvokeClientFrame>();
    client.send(first).await.expect("the conversation reads");
    let server = serve(
        &node.service(),
        authenticated_client().await,
        branches,
        progress,
        streams,
        Box::pin(frames),
    )
    .await;
    Invoke { client, server }
}

/// An `Invoke` whose client closes its stream without sending anything.
async fn invoke_without_frames(node: &FakeNode) -> Status {
    let (client, frames) = frame_channel::<InvokeClientFrame>();
    drop(client);
    serve(
        &node.service(),
        authenticated_client().await,
        BranchFrames::Declined,
        ProgressFrames::Declined,
        StreamsCapability::NotListed,
        Box::pin(frames),
    )
    .await
    .err()
    .expect("the invoke was refused")
}

fn frame(frame: invoke_client_frame::Frame) -> InvokeClientFrame {
    InvokeClientFrame { frame: Some(frame) }
}

fn header(header: CallHeader) -> InvokeClientFrame {
    frame(invoke_client_frame::Frame::Header(header))
}

fn create() -> CallHeader {
    CallHeader {
        op: "acme.orders.v1.Orders/Create".to_owned(),
        payload: Some(b"the request".to_vec()),
        ..CallHeader::default()
    }
}

impl Invoke {
    fn stream(&mut self) -> &mut FrameStream<InvokeServerFrame> {
        self.server.as_mut().expect("the invoke was accepted")
    }

    async fn next_frame(&mut self) -> InvokeServerFrame {
        next_frame(self.stream())
            .await
            .expect("a server frame")
            .expect("a frame, not a status")
    }

    async fn ended(&mut self) -> bool {
        next_frame(self.stream()).await.is_none()
    }

    async fn until_ended(&mut self) -> Vec<Result<InvokeServerFrame, Status>> {
        until_the_stream_ends(self.stream()).await
    }

    async fn send(&self, frame: invoke_client_frame::Frame) {
        self.client
            .send(InvokeClientFrame { frame: Some(frame) })
            .await
            .expect("the conversation reads");
    }

    fn refusal(self) -> Status {
        self.server.err().expect("the invoke was refused")
    }
}

#[tokio::test]
async fn the_first_frame_of_an_invoke_must_be_its_call_header() {
    let node = FakeNode::new();

    let refused = invoke(
        &node,
        frame(invoke_client_frame::Frame::Item(Item {
            seq: 1,
            payload: b"an item".to_vec(),
        })),
    )
    .await;

    let status = refused.refusal();
    assert_eq!(status.code(), Code::InvalidArgument);
    assert_eq!(
        status.message(),
        "the first frame of a call stream must be its header"
    );
    assert!(
        node.asked().admitted.is_empty(),
        "a broken protocol reaches no admission"
    );
}

#[tokio::test]
async fn an_invoke_whose_first_frame_carries_nothing_must_still_carry_its_header() {
    let node = FakeNode::new();

    let refused = invoke(&node, InvokeClientFrame { frame: None }).await;

    assert_eq!(
        refused.refusal().message(),
        "the first frame of a call stream must be its header"
    );
}

#[tokio::test]
async fn an_invoke_that_ends_before_its_header_is_refused() {
    let node = FakeNode::new();

    let refused = invoke_without_frames(&node).await;

    assert_eq!(refused.code(), Code::InvalidArgument);
    assert_eq!(
        refused.message(),
        "the call stream ended before its header frame"
    );
    assert!(
        node.asked().admitted.is_empty(),
        "a broken protocol reaches no admission"
    );
}

#[tokio::test]
async fn an_invoke_whose_client_stream_fails_carries_the_failure() {
    let node = FakeNode::new();
    let (client, frames) = frame_channel::<InvokeClientFrame>();
    client.fail(Status::cancelled("the caller hung up")).await;

    let refused = serve(
        &node.service(),
        authenticated_client().await,
        BranchFrames::Declined,
        ProgressFrames::Declined,
        StreamsCapability::NotListed,
        Box::pin(frames),
    )
    .await
    .err()
    .expect("the invoke was refused");

    assert_eq!(refused.code(), Code::Cancelled);
    assert_eq!(refused.message(), "the caller hung up");
}

#[tokio::test]
async fn the_call_header_becomes_the_admission_the_core_decides_on() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_admit(Ok(admitted_call(call_id)))
        .will_poll(Ok(Waiting::Answered(Finished {
            outcome: ok_outcome(),
            response: "".into(),
            branches: Vec::new(),
        })));
    let trace = TraceContext {
        traceparent: "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01".to_owned(),
        tracestate: "congo=t61rcWkgMzE".to_owned(),
        baggage: "userId=alice".to_owned(),
    };

    let mut invoke = invoke(
        &node,
        header(CallHeader {
            op: "acme.orders.v1.Orders/Create".to_owned(),
            payload: Some(b"the request".to_vec()),
            idempotency_key: "order-17".to_owned(),
            timeout: Some(prost_types::Duration {
                seconds: 5,
                nanos: 0,
            }),
            wait_for_responder: Some(prost_types::Duration {
                seconds: 2,
                nanos: 0,
            }),
            max_attempts: 3,
            target_group: "eu".to_owned(),
            metadata: HashMap::from([
                ("x-ostrel-meta-tenant".to_owned(), "acme".to_owned()),
                ("x-ostrel-meta-trace".to_owned(), "deep".to_owned()),
            ]),
            trace: Some(trace.clone()),
            type_name: "acme.orders.v1.CreateRequest".to_owned(),
            initial_credits: 7,
            initial_credit_bytes: 4096,
            ..CallHeader::default()
        }),
    )
    .await;
    invoke.next_frame().await;

    let asked = node.asked();
    let request = asked.admitted.first().expect("one admission");
    assert_eq!(request.op, "acme.orders.v1.Orders/Create");
    assert_eq!(request.payload, Some(b"the request".to_vec()));
    assert_eq!(
        request.type_name.as_deref(),
        Some("acme.orders.v1.CreateRequest")
    );
    assert_eq!(request.listener, listener());
    assert_eq!(request.node_id, node_id());
    assert_eq!(request.trace, trace);
    assert_eq!(request.user_token, None);
    assert_eq!(
        request.metadata,
        BTreeMap::from([
            ("x-ostrel-meta-tenant".to_owned(), "acme".to_owned()),
            ("x-ostrel-meta-trace".to_owned(), "deep".to_owned()),
        ]),
        "the metadata of a call header reaches the admission unchanged"
    );
    assert_eq!(
        request.options.timeout,
        Some(prost_types::Duration {
            seconds: 5,
            nanos: 0
        })
    );
    assert_eq!(
        request.options.wait_for_responder,
        Some(prost_types::Duration {
            seconds: 2,
            nanos: 0
        })
    );
    assert_eq!(request.options.max_attempts, Some(3));
    assert_eq!(request.options.target_group.as_deref(), Some("eu"));
    assert_eq!(request.options.idempotency_key.as_deref(), Some("order-17"));
    assert_eq!(request.options.initial_credits, 7);
    assert_eq!(request.options.initial_credit_bytes, 4096);
}

#[tokio::test]
async fn a_header_that_sets_no_option_leaves_the_ops_policy() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_admit(Ok(admitted_call(call_id)))
        .will_poll(Ok(Waiting::Answered(Finished {
            outcome: ok_outcome(),
            response: "".into(),
            branches: Vec::new(),
        })));

    let mut invoke = invoke(&node, header(create())).await;
    invoke.next_frame().await;

    let asked = node.asked();
    let request = asked.admitted.first().expect("one admission");
    assert_eq!(request.options.timeout, None);
    assert_eq!(request.options.wait_for_responder, None);
    assert_eq!(request.options.max_attempts, Some(0));
    assert_eq!(request.options.target_group, None);
    assert_eq!(request.options.idempotency_key, None);
    assert_eq!(request.options.initial_credits, 0);
    assert_eq!(request.options.initial_credit_bytes, 0);
    assert_eq!(request.type_name, None);
    assert_eq!(request.metadata, BTreeMap::new());
}

#[tokio::test]
async fn a_user_token_a_header_names_reaches_the_admission_that_refuses_it() {
    let node = FakeNode::new();
    node.will_admit(Err(AdmissionError::Rejected(
        Rejection::UserAuthNotAccepted,
    )));

    let mut invoke = invoke(
        &node,
        header(CallHeader {
            on_behalf_of: "a.user.jwt".to_owned(),
            ..create()
        }),
    )
    .await;
    let frame = invoke.next_frame().await;

    assert_eq!(
        node.asked()
            .admitted
            .first()
            .expect("one admission")
            .user_token
            .as_deref(),
        Some("a.user.jwt")
    );
    assert_eq!(
        frame,
        final_outcome(
            AdmissionError::Rejected(Rejection::UserAuthNotAccepted).outcome(),
            &[]
        )
    );
}

/// An `Invoke` on a listener that requires no client auth, whose RPC carried no `authorization` metadata.
async fn invoke_without_a_client(node: &FakeNode, first: InvokeClientFrame) -> Invoke {
    let authentication = public_authentication();
    let authenticated = authentication
        .authenticate(&MetadataMap::new())
        .expect("the judgement of a caller with no token waits for its header");
    let (client, frames) = frame_channel::<InvokeClientFrame>();
    client.send(first).await.expect("the conversation reads");
    let server = serve(
        &node.service_authenticating(authentication),
        authenticated,
        BranchFrames::Declined,
        ProgressFrames::Declined,
        StreamsCapability::NotListed,
        Box::pin(frames),
    )
    .await;
    Invoke { client, server }
}

#[tokio::test(start_paused = true)]
async fn a_caller_holding_a_user_token_alone_is_admitted_with_it_and_stays_the_caller_admission_identified_for_its_cancel()
 {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    let user = Caller {
        client: ClientIdentity::default(),
        user: [(
            "subject".to_owned(),
            AttributeValue::String(USER.to_owned()),
        )]
        .into_iter()
        .collect(),
        tenant: String::new(),
        anonymous: false,
    };
    node.will_admit_for(user, Ok(admitted_call(call_id)))
        .will_poll(Ok(Waiting::Poll {
            after: Duration::from_secs(1),
        }))
        .will_poll(Ok(Waiting::Poll {
            after: Duration::from_secs(1),
        }))
        .will_cancel(Ok(cancel_stopping(call_id)))
        .will_poll(Ok(Waiting::Answered(Finished {
            outcome: ok_outcome(),
            response: "".into(),
            branches: Vec::new(),
        })));
    let token = access_token().await;

    let mut invoke = invoke_without_a_client(
        &node,
        header(CallHeader {
            on_behalf_of: token.clone(),
            ..create()
        }),
    )
    .await;
    invoke.next_frame().await;
    invoke
        .send(invoke_client_frame::Frame::Cancel(CancelCall {
            reason: "no longer needed".to_owned(),
        }))
        .await;
    invoke.next_frame().await;

    let asked = node.asked();
    let request = asked.admitted.first().expect("one admission");
    assert_eq!(request.client_token, None);
    assert_eq!(request.user_token.as_deref(), Some(token.as_str()));
    assert_eq!(asked.cancelled.first().expect("one cancel").0, "");
    assert_eq!(
        asked
            .cancelling_users
            .first()
            .and_then(|user| user.get("subject")),
        Some(&AttributeValue::String(USER.to_owned()))
    );
}

#[tokio::test]
async fn a_caller_holding_no_token_at_all_reaches_the_admission_that_refuses_it() {
    let node = FakeNode::new();
    node.will_admit(Err(AdmissionError::Rejected(Rejection::UserTokenRequired)));

    let mut invoke = invoke_without_a_client(&node, header(create())).await;
    let frame = invoke.next_frame().await;

    let asked = node.asked();
    let request = asked.admitted.first().expect("one admission");
    assert_eq!((&request.client_token, &request.user_token), (&None, &None));
    assert_eq!(
        frame,
        final_outcome(
            AdmissionError::Rejected(Rejection::UserTokenRequired).outcome(),
            &[]
        )
    );
}

#[tokio::test]
async fn an_admitted_call_is_accepted_and_then_final() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_admit(Ok(admitted_call(call_id)))
        .will_poll(Ok(Waiting::Answered(Finished {
            outcome: ok_outcome(),
            response: "the response".into(),
            branches: Vec::new(),
        })));

    let mut invoke = invoke(&node, header(create())).await;

    assert_eq!(
        invoke.next_frame().await,
        accepted(&admitted_call(call_id), node.keepalive_interval())
    );
    assert_eq!(
        invoke.next_frame().await,
        final_outcome(ok_outcome(), b"the response")
    );
    assert!(invoke.ended().await, "the rpc completes OK after its final");
}

fn branch_of(
    group: &str,
    payload: &[u8],
) -> ostrel_gateway_proto::ostrel::gateway::v1::BranchResult {
    ostrel_gateway_proto::ostrel::gateway::v1::BranchResult {
        group: group.to_owned(),
        outcome: Some(ok_outcome()),
        payload: payload.to_vec(),
    }
}

#[tokio::test]
async fn a_caller_that_lists_broadcast_is_sent_a_branch_between_its_accepted_and_its_final() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_admit(Ok(admitted_call(call_id)))
        .will_poll_with_branches(Ok(Polled {
            progress: None,
            branches: vec![branch_of("eu", b"e")],
            waiting: Waiting::Answered(Finished {
                outcome: ok_outcome(),
                response: Vec::new().into(),
                branches: vec![branch_of("eu", b"e")],
            }),
        }));

    let mut invoke = invoke_sending(&node, header(create()), BranchFrames::Wanted).await;

    assert_eq!(
        invoke.next_frame().await,
        accepted(&admitted_call(call_id), node.keepalive_interval())
    );
    assert_eq!(
        invoke.next_frame().await,
        branch_frame(branch_of("eu", b"e"))
    );
    let last = invoke.next_frame().await;
    let Some(Frame::Final(ending)) = last.frame else {
        panic!("the call ends with a final frame, got {last:?}");
    };
    assert_eq!(ending.branches, vec![branch_of("eu", b"e")]);
    assert!(invoke.ended().await, "the rpc completes OK after its final");
}

#[tokio::test]
async fn a_caller_that_does_not_list_broadcast_is_sent_its_final_alone() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_admit(Ok(admitted_call(call_id)))
        .will_poll(Ok(Waiting::Answered(Finished {
            outcome: ok_outcome(),
            response: Vec::new().into(),
            branches: vec![branch_of("eu", b"e")],
        })));

    let mut invoke = invoke(&node, header(create())).await;

    invoke.next_frame().await;
    let last = invoke.next_frame().await;
    let Some(Frame::Final(ending)) = last.frame else {
        panic!("the call ends with a final frame, got {last:?}");
    };
    assert_eq!(ending.branches, vec![branch_of("eu", b"e")]);
    assert!(invoke.ended().await);
    assert_eq!(
        node.asked().branch_polled,
        Vec::new(),
        "the branches of a caller that did not ask for them are not read"
    );
}

#[tokio::test]
async fn every_call_the_admission_refuses_gets_a_final_without_an_accepted() {
    let call_id = CallId::generate();
    let refusals = [
        AdmissionError::Rejected(Rejection::PayloadMissing),
        AdmissionError::Rejected(Rejection::IdempotencyKeyNotAccepted),
        AdmissionError::Unavailable,
        AdmissionError::BackendAmbiguous { call_id },
        AdmissionError::BackendContradicted { call_id },
    ];

    for refusal in refusals {
        let node = FakeNode::new();
        node.will_admit(Err(refusal.clone()));

        let mut invoke = invoke(&node, header(create())).await;

        assert_eq!(
            invoke.next_frame().await,
            final_outcome(refusal.outcome(), &[]),
            "{refusal:?} reaches the caller as a final frame"
        );
        assert!(
            invoke.ended().await,
            "{refusal:?} ends the rpc with status OK"
        );
    }
}

#[tokio::test]
async fn an_admitted_call_whose_caller_stopped_reading_is_not_waited_on() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_admit(Ok(admitted_call(call_id)));

    let invoke = invoke(&node, header(create())).await;
    drop(invoke.server);
    conversation_ended(&invoke.client).await;

    assert_eq!(
        node.asked().admitted.len(),
        1,
        "the call was admitted before its caller went away"
    );
    assert!(
        node.asked().polled.is_empty(),
        "a caller that is gone has nothing read for it"
    );
}

#[tokio::test]
async fn an_admitted_call_is_never_answered_rejected_whatever_a_second_read_of_its_user_token_would_say()
 {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_admit(Ok(admitted_call(call_id)))
        .will_poll(Ok(finished_ok()));

    let mut invoke = invoke(
        &node,
        header(CallHeader {
            on_behalf_of: "a.user.jwt".to_owned(),
            ..create()
        }),
    )
    .await;

    assert_eq!(
        accepted_of(invoke.next_frame().await).call_id,
        call_id.to_string(),
        "a call the node recorded is told its call id"
    );
}

#[tokio::test]
async fn a_rejected_call_names_what_was_wrong_with_it() {
    let node = FakeNode::new();
    node.will_admit(Err(AdmissionError::Rejected(Rejection::UnknownOp)));

    let mut invoke = invoke(&node, header(create())).await;
    let frame = invoke.next_frame().await;

    let Some(Frame::Final(ending)) = frame.frame else {
        panic!("a refused call ends with a final frame, got {frame:?}");
    };
    let outcome = ending.outcome.expect("an outcome");
    assert_eq!(outcome.code(), OutcomeCode::Rejected);
    assert_eq!(outcome.reject_reason(), RejectReason::NotFound);
    assert_eq!(outcome.detail, "unknown op");
}

#[tokio::test(start_paused = true)]
async fn an_accepted_call_takes_a_cancel_from_its_own_stream() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_admit(Ok(admitted_call(call_id)))
        .will_poll(Ok(Waiting::Poll {
            after: Duration::from_secs(1),
        }))
        .will_poll(Ok(Waiting::Poll {
            after: Duration::from_secs(1),
        }))
        .will_cancel(Ok(cancel_stopping(call_id)))
        .will_poll(Ok(Waiting::Answered(Finished {
            outcome: ok_outcome(),
            response: "".into(),
            branches: Vec::new(),
        })));

    let mut invoke = invoke(&node, header(create())).await;
    invoke.next_frame().await;
    invoke
        .send(invoke_client_frame::Frame::Cancel(CancelCall {
            reason: "no longer needed".to_owned(),
        }))
        .await;
    invoke.next_frame().await;

    assert_eq!(
        node.asked().cancelled.first().expect("one cancel").0,
        CLIENT
    );
}

async fn cancel_on_its_own_stream(node: &FakeNode) {
    let mut invoke = invoke(node, header(create())).await;
    invoke.next_frame().await;
    invoke
        .send(invoke_client_frame::Frame::Cancel(CancelCall {
            reason: "no longer needed".to_owned(),
        }))
        .await;
    invoke.next_frame().await;
}

fn will_serve_a_cancel(node: &FakeNode, call: AdmittedCall) {
    let call_id = call.call_id;
    node.will_admit(Ok(call))
        .will_poll(Ok(Waiting::Poll {
            after: Duration::from_secs(1),
        }))
        .will_poll(Ok(Waiting::Poll {
            after: Duration::from_secs(1),
        }))
        .will_cancel(Ok(cancel_stopping(call_id)))
        .will_poll(Ok(Waiting::Answered(Finished {
            outcome: ok_outcome(),
            response: "".into(),
            branches: Vec::new(),
        })));
}

#[tokio::test(start_paused = true)]
async fn the_party_that_made_a_call_cancels_it_from_its_own_stream_with_the_role_of_its_maker() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    will_serve_a_cancel(&node, admitted_call(call_id));

    cancel_on_its_own_stream(&node).await;

    assert_eq!(node.asked().roles, vec![CallRole::MadeTheCall]);
    let cancelled = node.asked().cancelled.clone();
    assert_eq!(
        cancelled
            .iter()
            .map(|(by, id, reason)| (by.as_str(), *id, reason.as_str()))
            .collect::<Vec<_>>(),
        [(CLIENT, call_id, "no longer needed")],
        "the cancel names the call of the stream, by the client that made it, with the reason it sent"
    );
}

#[tokio::test(start_paused = true)]
async fn a_party_that_joined_a_call_by_its_key_cancels_it_from_its_stream_as_the_cancel_rule_says()
{
    let call_id = CallId::generate();
    let node = FakeNode::new();
    will_serve_a_cancel(
        &node,
        AdmittedCall {
            attached: true,
            ..admitted_call(call_id)
        },
    );

    cancel_on_its_own_stream(&node).await;

    assert_eq!(
        node.asked().roles,
        vec![CallRole::Attached],
        "it did not make the call, so the rule judges it"
    );
    assert_eq!(node.asked().cancelled.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn an_accepted_call_refuses_a_credit_grant_on_its_own_stream() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_admit(Ok(admitted_call(call_id)))
        .will_keep_waiting(Duration::from_secs(1), 10);

    let mut invoke = invoke(&node, header(create())).await;
    invoke.next_frame().await;
    invoke
        .send(invoke_client_frame::Frame::Credits(Credits {
            items: 1,
            bytes: 0,
        }))
        .await;

    let status = next_frame(invoke.stream())
        .await
        .expect("a status")
        .expect_err("the stream fails");
    assert_eq!(status.code(), Code::InvalidArgument);
    assert_eq!(
        status.message(),
        "an accepted request-response call takes only a cancel or a detach frame"
    );
}

#[tokio::test(start_paused = true)]
async fn an_accepted_call_takes_a_detach_from_its_own_stream() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_admit(Ok(admitted_call(call_id)))
        .will_keep_waiting(Duration::from_secs(1), 10);

    let mut invoke = invoke(&node, header(create())).await;
    invoke.next_frame().await;
    invoke
        .send(invoke_client_frame::Frame::Detach(Detach {}))
        .await;

    assert!(invoke.ended().await, "a detached stream closes");
}

fn user_of(attributes: &[(&str, &str)]) -> Caller {
    Caller {
        client: ClientIdentity::default(),
        user: attributes
            .iter()
            .map(|(name, value)| {
                (
                    (*name).to_owned(),
                    AttributeValue::String((*value).to_owned()),
                )
            })
            .collect(),
        tenant: String::new(),
        anonymous: false,
    }
}

#[tokio::test(start_paused = true)]
async fn what_an_invoke_logs_carries_the_attributes_of_its_user_that_the_node_is_told_to_log_and_no_other()
 {
    let (logs, _logger) = capturing_logs();
    let call_id = CallId::generate();
    let node = FakeNode::logging_user_attributes(&["email"]);
    node.will_admit_for(
        user_of(&[
            ("subject", "alice-subject"),
            ("email", "alice@acme.example"),
        ]),
        Ok(admitted_call(call_id)),
    )
    .will_poll(Ok(Waiting::Poll {
        after: Duration::from_secs(1),
    }))
    .will_poll(Ok(Waiting::Poll {
        after: Duration::from_secs(1),
    }))
    .will_cancel(Err(CallRefused::NotFound { call_id }))
    .will_poll(Ok(Waiting::Answered(Finished {
        outcome: ok_outcome(),
        response: "".into(),
        branches: Vec::new(),
    })));
    let mut invoke = invoke(&node, header(create())).await;
    invoke.next_frame().await;

    invoke
        .send(invoke_client_frame::Frame::Cancel(CancelCall {
            reason: "no longer needed".to_owned(),
        }))
        .await;
    invoke.next_frame().await;

    let line = logs
        .line_with("a cancel from a call's own stream failed")
        .expect("the failed cancel is logged");
    assert!(line.contains("alice@acme.example"), "{line}");
    let everything = logs.text();
    assert!(!everything.contains("alice-subject"), "{everything}");
}

#[tokio::test(start_paused = true)]
async fn what_an_invoke_logs_carries_no_attribute_of_its_user_where_the_node_is_told_to_log_none() {
    let (logs, _logger) = capturing_logs();
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_admit_for(
        user_of(&[("subject", "alice-subject")]),
        Ok(admitted_call(call_id)),
    )
    .will_poll(Ok(Waiting::Poll {
        after: Duration::from_secs(1),
    }))
    .will_poll(Ok(Waiting::Poll {
        after: Duration::from_secs(1),
    }))
    .will_cancel(Err(CallRefused::NotFound { call_id }))
    .will_poll(Ok(Waiting::Answered(Finished {
        outcome: ok_outcome(),
        response: "".into(),
        branches: Vec::new(),
    })));
    let mut invoke = invoke(&node, header(create())).await;
    invoke.next_frame().await;

    invoke
        .send(invoke_client_frame::Frame::Cancel(CancelCall {
            reason: "no longer needed".to_owned(),
        }))
        .await;
    invoke.next_frame().await;

    assert!(
        logs.line_with("a cancel from a call's own stream failed")
            .is_some(),
        "the failed cancel is logged, so the call's context had its say"
    );
    let everything = logs.text();
    assert!(!everything.contains("alice-subject"), "{everything}");
}

const CALLERS_TRACEPARENT: &str = "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01";

#[tokio::test(start_paused = true)]
async fn what_an_invoke_logs_is_in_the_context_of_its_call_and_holds_neither_its_payload_nor_its_token()
 {
    let (logs, _logger) = capturing_logs();
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_admit(Ok(AdmittedCall {
        log_trace: Some(ostrel_core::call_log::LogTrace {
            trace_id: ostrel_core::trace_context::TraceId::from_traceparent(CALLERS_TRACEPARENT)
                .expect("a trace id"),
            call_span: ostrel_core::responders::SpanId::from_nonzero(
                std::num::NonZeroU64::new(0xa1).expect("a span number"),
            ),
        }),
        ..admitted_call(call_id)
    }))
    .will_poll(Ok(Waiting::Poll {
        after: Duration::from_secs(1),
    }))
    .will_poll(Ok(Waiting::Poll {
        after: Duration::from_secs(1),
    }))
    .will_cancel(Err(CallRefused::NotFound { call_id }))
    .will_poll(Ok(Waiting::Answered(Finished {
        outcome: ok_outcome(),
        response: "".into(),
        branches: Vec::new(),
    })));
    let mut invoke = invoke(
        &node,
        header(CallHeader {
            payload: Some(b"SECRET-REQUEST-PAYLOAD".to_vec()),
            trace: Some(TraceContext {
                traceparent: CALLERS_TRACEPARENT.to_owned(),
                ..TraceContext::default()
            }),
            ..create()
        }),
    )
    .await;
    invoke.next_frame().await;

    invoke
        .send(invoke_client_frame::Frame::Cancel(CancelCall {
            reason: "no longer needed".to_owned(),
        }))
        .await;
    let ended = invoke.next_frame().await;

    assert_eq!(ended, final_outcome(ok_outcome(), &[]));
    let line = logs
        .line_with("a cancel from a call's own stream failed")
        .expect("the failed cancel is logged");
    for field in [
        format!("call{{call_id={call_id}"),
        "trace_id=0af7651916cd43dd8448eb211c80319c".to_owned(),
        "span_id=00000000000000a1".to_owned(),
        "op=acme.orders.v1.Orders/Create".to_owned(),
        format!("client_id=\"{CLIENT}\""),
    ] {
        assert!(line.contains(&field), "{field} is not in {line}");
    }
    let everything = logs.text();
    assert!(
        !everything.contains("SECRET-REQUEST-PAYLOAD"),
        "the payload of a call is never logged: {everything}"
    );
    assert!(
        !everything.contains(&access_token().await),
        "the token of a call is never logged: {everything}"
    );
}

fn accepted_of(frame: InvokeServerFrame) -> ostrel_gateway_proto::ostrel::gateway::v1::Accepted {
    match frame.frame {
        Some(Frame::Accepted(accepted)) => accepted,
        other => panic!("expected an accepted frame, got {other:?}"),
    }
}

fn finished_ok() -> Waiting {
    Waiting::Answered(Finished {
        outcome: ok_outcome(),
        response: "the response".into(),
        branches: Vec::new(),
    })
}

#[tokio::test]
async fn accepted_tells_the_caller_the_keepalive_interval_the_node_keeps() {
    let node = FakeNode::keeping_alive_every(Duration::from_millis(7_500));
    node.will_admit(Ok(admitted_call(CallId::generate())))
        .will_poll(Ok(finished_ok()));

    let mut invoke = invoke(&node, header(create())).await;

    assert_eq!(
        accepted_of(invoke.next_frame().await).keepalive_interval,
        Some(prost_types::Duration {
            seconds: 7,
            nanos: 500_000_000
        })
    );
}

#[tokio::test]
async fn accepted_names_the_interval_of_the_node_that_admitted_not_a_constant() {
    let node = FakeNode::keeping_alive_every(Duration::from_secs(3));
    node.will_admit(Ok(admitted_call(CallId::generate())))
        .will_poll(Ok(finished_ok()));

    let mut invoke = invoke(&node, header(create())).await;

    assert_eq!(
        accepted_of(invoke.next_frame().await).keepalive_interval,
        Some(prost_types::Duration {
            seconds: 3,
            nanos: 0
        })
    );
}

#[tokio::test]
async fn accepted_says_attached_for_a_duplicate_and_not_for_a_new_call() {
    let node = FakeNode::new();
    node.will_admit(Ok(AdmittedCall {
        attached: true,
        ..admitted_call(CallId::generate())
    }))
    .will_poll(Ok(finished_ok()))
    .will_admit(Ok(admitted_call(CallId::generate())))
    .will_poll(Ok(finished_ok()));

    let mut duplicate = invoke(&node, header(create())).await;
    let mut original = invoke(&node, header(create())).await;

    assert!(accepted_of(duplicate.next_frame().await).attached);
    assert!(!accepted_of(original.next_frame().await).attached);
}

#[tokio::test]
async fn a_caller_that_joined_a_call_is_sent_an_accepted_with_every_value_of_that_call() {
    let node = FakeNode::keeping_alive_every(Duration::from_millis(1_500));
    let call_id = CallId::generate();
    node.will_admit(Ok(AdmittedCall {
        attached: true,
        deprecated: true,
        revision: 5,
        effective_timeout: Duration::from_secs(20),
        effective_wait_for_responder: Duration::from_secs(2),
        effective_max_attempts: 4,
        ..admitted_call(call_id)
    }))
    .will_poll(Ok(finished_ok()));

    let mut duplicate = invoke(&node, header(create())).await;

    assert_eq!(
        accepted_of(duplicate.next_frame().await),
        ostrel_gateway_proto::ostrel::gateway::v1::Accepted {
            call_id: call_id.to_string(),
            attached: true,
            deprecated: true,
            revision: 5,
            deadline: Some(prost_types::Timestamp {
                seconds: 1_800_000_030,
                nanos: 0
            }),
            effective_timeout: Some(prost_types::Duration {
                seconds: 20,
                nanos: 0
            }),
            effective_max_attempts: 4,
            effective_wait_for_responder: Some(prost_types::Duration {
                seconds: 2,
                nanos: 0
            }),
            keepalive_interval: Some(prost_types::Duration {
                seconds: 1,
                nanos: 500_000_000
            }),
            up_credits: 0,
            up_credit_bytes: 0,
        }
    );
}

fn reported(percent: u32, message: &str) -> ostrel_core::attachments::Reported {
    ostrel_core::attachments::Reported {
        report: ostrel_gateway_proto::ostrel::gateway::v1::Progress {
            percent: Some(percent),
            message: message.to_owned(),
            at: None,
        },
        read_at: ostrel_gateway_proto::identifiers::Ts::try_from(10_000_000_i64)
            .expect("an instant"),
    }
}

#[tokio::test(start_paused = true)]
async fn a_caller_that_lists_progress_is_sent_the_report_of_its_call_between_its_accepted_and_its_final()
 {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_admit(Ok(admitted_call(call_id)))
        .will_poll_with_progress(Ok(Polled {
            branches: Vec::new(),
            waiting: Waiting::Poll {
                after: Duration::from_secs(1),
            },
            progress: Some(reported(40, "exporting")),
        }))
        .will_poll_with_progress(Ok(Polled {
            branches: Vec::new(),
            waiting: Waiting::Answered(Finished {
                outcome: ok_outcome(),
                response: Vec::new().into(),
                branches: Vec::new(),
            }),
            progress: None,
        }));

    let mut invoke = invoke_listing(
        &node,
        header(create()),
        BranchFrames::Declined,
        ProgressFrames::Wanted,
    )
    .await;

    assert_eq!(
        invoke.next_frame().await,
        accepted(&admitted_call(call_id), node.keepalive_interval())
    );
    assert_eq!(
        invoke.next_frame().await,
        crate::gateway::frames::progress_frame(reported(40, "exporting").report)
    );
    let last = invoke.next_frame().await;
    assert!(matches!(last.frame, Some(Frame::Final(_))), "{last:?}");
}

#[tokio::test]
async fn a_call_is_admitted_with_the_streams_capability_its_caller_lists() {
    for streams in [StreamsCapability::Listed, StreamsCapability::NotListed] {
        let node = FakeNode::new();
        node.will_admit(Err(AdmissionError::Rejected(Rejection::UnknownOp)));

        let mut invoke = invoke_listing_streams(
            &node,
            header(create()),
            (BranchFrames::Declined, ProgressFrames::Declined),
            streams,
        )
        .await;
        invoke.next_frame().await;

        assert_eq!(
            node.asked()
                .admitted
                .iter()
                .map(|request| request.streams)
                .collect::<Vec<_>>(),
            [streams]
        );
    }
}

// ---- the streams a user holds

/// An `Invoke` of the user the fixtures' token names, which the node answers with a call that waits.
async fn user_invoke(node: &FakeNode) -> Invoke {
    invoke_without_a_client(
        node,
        header(CallHeader {
            on_behalf_of: access_token().await,
            ..create()
        }),
    )
    .await
}

fn waiting_node(streams_per_user: usize) -> FakeNode {
    let node = FakeNode::capping_user_streams(streams_per_user);
    node.will_admit_for(user_caller(), Ok(admitted_call(CallId::generate())))
        .will_admit_for(user_caller(), Ok(admitted_call(CallId::generate())))
        .will_keep_waiting(Duration::from_hours(1), 10);
    node
}

fn user_caller() -> Caller {
    Caller {
        client: ClientIdentity::default(),
        user: [(
            "subject".to_owned(),
            AttributeValue::String(USER.to_owned()),
        )]
        .into_iter()
        .collect(),
        tenant: String::new(),
        anonymous: false,
    }
}

#[tokio::test(start_paused = true)]
async fn a_user_at_the_cap_of_streams_is_refused_before_its_call_reaches_the_admission() {
    let node = waiting_node(1);
    let mut held = user_invoke(&node).await;
    held.next_frame().await;

    let refused = user_invoke(&node).await.refusal();

    assert_eq!(refused.code(), Code::ResourceExhausted);
    assert_eq!(
        refused.message(),
        "the user holds 1 streams on this listener, the most it allows"
    );
    assert_eq!(
        node.asked().admitted.len(),
        1,
        "the refused call was never admitted"
    );
}

#[tokio::test(start_paused = true)]
async fn a_user_under_the_cap_is_admitted_and_a_place_ended_is_given_back() {
    let node = waiting_node(1);
    let mut first = user_invoke(&node).await;
    first.next_frame().await;
    first
        .send(invoke_client_frame::Frame::Detach(Detach {}))
        .await;
    first.until_ended().await;

    let mut second = user_invoke(&node).await;

    second.next_frame().await;
    assert_eq!(node.asked().admitted.len(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_caller_with_no_user_token_is_not_counted_against_a_user_at_the_cap() {
    let node = waiting_node(1);
    let mut held = user_invoke(&node).await;
    held.next_frame().await;

    let mut client = invoke(&node, header(create())).await;

    client.next_frame().await;
    assert_eq!(node.asked().admitted.len(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_user_token_the_node_refuses_holds_no_place_and_reaches_the_admission_that_refuses_it() {
    let node = FakeNode::capping_user_streams(0);
    node.will_admit(Err(AdmissionError::Rejected(Rejection::UserTokenRequired)));

    let mut invoke = invoke_without_a_client(
        &node,
        header(CallHeader {
            on_behalf_of: "a.user.jwt".to_owned(),
            ..create()
        }),
    )
    .await;
    let frame = invoke.next_frame().await;

    assert_eq!(
        frame,
        final_outcome(
            AdmissionError::Rejected(Rejection::UserTokenRequired).outcome(),
            &[]
        )
    );
    assert_eq!(node.asked().admitted.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_call_the_admission_refused_after_the_user_took_a_slot_gives_the_slot_back() {
    let node = FakeNode::capping_user_streams(1);
    node.will_admit_for(
        user_caller(),
        Err(AdmissionError::Rejected(Rejection::UserTokenRequired)),
    )
    .will_admit_for(user_caller(), Ok(admitted_call(CallId::generate())))
    .will_keep_waiting(Duration::from_hours(1), 10);
    let mut refused = user_invoke(&node).await;
    assert_eq!(
        refused.next_frame().await,
        final_outcome(
            AdmissionError::Rejected(Rejection::UserTokenRequired).outcome(),
            &[]
        )
    );
    refused.until_ended().await;

    let mut second = user_invoke(&node).await;

    second.next_frame().await;
    assert_eq!(node.asked().admitted.len(), 2);
}

/// An `Attach` of the user the fixtures' token names to `call_id`, on a listener that trusts its issuer.
async fn user_attach_to(
    node: &FakeNode,
    call_id: CallId,
) -> (
    FrameSink<ostrel_gateway_proto::ostrel::gateway::v1::AttachClientFrame>,
    Result<FrameStream<InvokeServerFrame>, Status>,
) {
    use ostrel_gateway_proto::ostrel::gateway::v1::{
        AttachClientFrame, AttachHeader, attach_client_frame,
    };
    let (client, frames) = frame_channel::<AttachClientFrame>();
    client
        .send(AttachClientFrame {
            frame: Some(attach_client_frame::Frame::Header(AttachHeader {
                call_id: call_id.to_string(),
                on_behalf_of: access_token().await,
                ..AttachHeader::default()
            })),
        })
        .await
        .expect("the conversation reads");
    let streams = crate::gateway::attach::serve(
        &node.service_authenticating(authentication_trusting_users()),
        authenticated_client().await,
        BranchFrames::Declined,
        ProgressFrames::Declined,
        Box::pin(frames),
    )
    .await;
    (client, streams)
}

#[tokio::test(start_paused = true)]
async fn the_invoke_and_attach_streams_of_a_user_are_one_count() {
    let call_id = CallId::generate();
    let node = waiting_node(1);
    node.will_attach(Ok(ostrel_core::attachments::Attached::Waiting(
        Attachment::new(call_id, crate::gateway::test_support::deadline()),
    )));
    let mut invoke_held = user_invoke(&node).await;
    invoke_held.next_frame().await;

    let (_refused_client, attach_refused) = user_attach_to(&node, call_id).await;
    let attach_refused = attach_refused.err().expect("the invoke holds the one slot");
    invoke_held
        .send(invoke_client_frame::Frame::Detach(Detach {}))
        .await;
    invoke_held.until_ended().await;
    let (_attach_client, attach_held) = user_attach_to(&node, call_id).await;
    let mut attach_held = attach_held.expect("the invoke gave its slot back");
    let invoke_refused = user_invoke(&node).await.refusal();

    assert_eq!(attach_refused.code(), Code::ResourceExhausted);
    assert_eq!(invoke_refused.code(), Code::ResourceExhausted);
    assert_eq!(
        invoke_refused.message(),
        "the user holds 1 streams on this listener, the most it allows"
    );
    assert!(
        crate::gateway::test_support::within_real_time(
            "the attach to speak",
            next_frame(&mut attach_held)
        )
        .await
        .is_some(),
        "the attach is open"
    );
}

#[tokio::test(start_paused = true)]
async fn a_verified_user_with_no_text_subject_is_admitted_uncounted_and_the_node_says_so() {
    let (logs, _logging) = capturing_logs();
    let call_id = CallId::generate();
    let node = FakeNode::capping_user_streams(0);
    node.will_admit(Ok(admitted_call(call_id)))
        .will_keep_waiting(Duration::from_hours(1), 10);
    let (client, frames) = frame_channel::<InvokeClientFrame>();
    client
        .send(header(CallHeader {
            on_behalf_of: access_token().await,
            ..create()
        }))
        .await
        .expect("the conversation reads");

    let server = serve(
        &node.service_authenticating(authentication_trusting_users_with_no_subject()),
        authenticated_client().await,
        BranchFrames::Declined,
        ProgressFrames::Declined,
        StreamsCapability::NotListed,
        Box::pin(frames),
    )
    .await;
    let mut invoke = Invoke { client, server };
    invoke.next_frame().await;

    assert_eq!(
        node.asked().admitted.len(),
        1,
        "the cap of nothing did not count it"
    );
    let said = logs.lines_with("names no text subject");
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("WARN"), "{said:?}");
}
