use std::time::Duration;

use ostrel_core::attachments::{
    CallLookup, CallRefused, CallState, CancelAnswer, Finished, InProgress, Standing,
};
use ostrel_core::cancellation::{CancelReason, CancelResult};
use ostrel_gateway_proto::identifiers::{CallId, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    CallState as WireState, CallStatus, CancelRequest, GetCallRequest, Outcome, OutcomeCode,
    cancel_request,
};
use tonic::{Code, Request};

use super::*;
use crate::gateway::test_support::{
    CLIENT, FakeNode, authentication_limited_to, bearer_metadata, cancel_finished, cancel_stopping,
    deadline, ok_outcome,
};

fn op() -> OpId {
    "acme.orders.v1.Orders/Create".parse().expect("an op id")
}

fn running() -> CallLookup {
    CallLookup::InProgress {
        op: op(),
        progress: InProgress {
            state: CallState::Running,
            deadline: deadline(),
            timeout: Duration::from_secs(30),
            cancel_requested: false,
            progress: None,
            pending_outcome: None,
            pending_branches: Vec::new(),
            attempts: 0,
        },
    }
}

fn finished() -> CallLookup {
    CallLookup::Finished {
        op: op(),
        cancel_requested: false,
        finished: Finished {
            outcome: ok_outcome(),
            response: "the response".into(),
            branches: Vec::new(),
        },
    }
}

async fn authenticated<T>(message: T) -> Request<T> {
    let mut request = Request::new(message);
    *request.metadata_mut() = bearer_metadata().await;
    request
}

/// An authenticated request that names the SDK it comes from.
async fn of_sdk<T>(message: T, sdk: &str) -> Request<T> {
    let mut request = authenticated(message).await;
    request
        .metadata_mut()
        .insert("ostrel-sdk", sdk.parse().expect("a metadata value"));
    request
}

#[tokio::test]
async fn a_status_read_of_an_sdk_this_release_no_longer_serves_is_refused() {
    let node = FakeNode::new();

    let refusal = node
        .service()
        .get_call(
            of_sdk(
                GetCallRequest {
                    call_id: CallId::generate().to_string(),
                    include_result: false,
                    on_behalf_of: String::new(),
                },
                "ostrel-java/1.2.0",
            )
            .await,
        )
        .await
        .expect_err("an sdk below the window is refused");

    assert_eq!(refusal.code(), Code::FailedPrecondition);
    assert_eq!(
        refusal.message(),
        "the sdk of this request is older than this release of Ostrel serves"
    );
    assert!(
        node.asked().looked_up.is_empty(),
        "a refused question reads no call"
    );
}

#[tokio::test]
async fn a_cancel_of_an_sdk_this_release_no_longer_serves_is_refused() {
    let node = FakeNode::new();

    let refusal = node
        .service()
        .cancel(
            of_sdk(
                CancelRequest {
                    selector: Some(cancel_request::Selector::CallId(
                        CallId::generate().to_string(),
                    )),
                    reason: String::new(),
                    on_behalf_of: String::new(),
                },
                "ostrel-java/1.2.0",
            )
            .await,
        )
        .await
        .expect_err("an sdk below the window is refused");

    assert_eq!(refusal.code(), Code::FailedPrecondition);
    assert!(
        node.asked().cancelled.is_empty(),
        "a refused request cancels nothing"
    );
}

#[tokio::test]
async fn a_status_read_of_a_deprecated_sdk_is_answered() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_look_up(Ok(running()));

    let status = node
        .service()
        .get_call(
            of_sdk(
                GetCallRequest {
                    call_id: call_id.to_string(),
                    include_result: false,
                    on_behalf_of: String::new(),
                },
                "ostrel-java/1.4.0",
            )
            .await,
        )
        .await
        .expect("a deprecated sdk still reads a call")
        .into_inner();

    assert_eq!(status.call_id, call_id.to_string());
}

#[tokio::test]
async fn a_status_read_of_an_sdk_this_node_cannot_read_is_answered() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_look_up(Ok(running()));

    let status = node
        .service()
        .get_call(
            of_sdk(
                GetCallRequest {
                    call_id: call_id.to_string(),
                    include_result: false,
                    on_behalf_of: String::new(),
                },
                "whatever",
            )
            .await,
        )
        .await
        .expect("an unknown sdk still reads a call")
        .into_inner();

    assert_eq!(status.call_id, call_id.to_string());
}

#[tokio::test]
async fn a_status_read_answers_where_the_call_stands() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_look_up(Ok(running()));

    let status = node
        .service()
        .get_call(
            authenticated(GetCallRequest {
                call_id: call_id.to_string(),
                include_result: false,
                on_behalf_of: String::new(),
            })
            .await,
        )
        .await
        .expect("a running call has a status")
        .into_inner();

    assert_eq!(status.call_id, call_id.to_string());
    assert_eq!(status.op, op().to_string(), "the call names its own op");
    assert_eq!(status.state, i32::from(WireState::Running));
    assert_eq!(
        node.asked().looked_up,
        vec![(CLIENT.to_owned(), call_id)],
        "the party asking is the client the rpc authenticated"
    );
}

#[tokio::test]
async fn a_status_read_carries_the_result_when_it_asks_for_it() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_look_up(Ok(finished()));

    let status = node
        .service()
        .get_call(
            authenticated(GetCallRequest {
                call_id: call_id.to_string(),
                include_result: true,
                on_behalf_of: String::new(),
            })
            .await,
        )
        .await
        .expect("a finished call has a status")
        .into_inner();

    assert_eq!(status.payload, b"the response".to_vec());
    assert_eq!(status.outcome, Some(ok_outcome()));
}

#[tokio::test]
async fn a_status_read_without_a_token_is_unauthenticated_and_reads_nothing() {
    let node = FakeNode::new();

    let refusal = node
        .service()
        .get_call(Request::new(GetCallRequest {
            call_id: CallId::generate().to_string(),
            include_result: false,
            on_behalf_of: String::new(),
        }))
        .await
        .expect_err("an rpc without a token is refused");

    assert_eq!(refusal.code(), Code::Unauthenticated);
    assert_eq!(refusal.message(), "the client access token is missing");
    assert!(
        node.asked().looked_up.is_empty(),
        "an unauthenticated rpc reaches no call"
    );
}

#[tokio::test]
async fn a_status_read_that_names_no_call_is_refused() {
    let node = FakeNode::new();

    let refusal = node
        .service()
        .get_call(
            authenticated(GetCallRequest {
                call_id: "not-a-call-id".to_owned(),
                include_result: false,
                on_behalf_of: String::new(),
            })
            .await,
        )
        .await
        .expect_err("a malformed call id is refused");

    assert_eq!(refusal.code(), Code::InvalidArgument);
    assert_eq!(
        refusal.message(),
        "the frame names no call: identifier must start with `c_`"
    );
    assert!(
        node.asked().looked_up.is_empty(),
        "a refused question reads no call"
    );
}

#[tokio::test]
async fn a_status_read_that_names_a_user_is_refused_where_the_node_trusts_no_user_issuer() {
    let node = FakeNode::new();

    let refusal = node
        .service()
        .get_call(
            authenticated(GetCallRequest {
                call_id: CallId::generate().to_string(),
                include_result: false,
                on_behalf_of: "a.user.jwt".to_owned(),
            })
            .await,
        )
        .await
        .expect_err("a user token is refused");

    assert_eq!(refusal.code(), Code::Unauthenticated);
    assert_eq!(refusal.message(), "the user token is not valid");
    assert!(
        node.asked().looked_up.is_empty(),
        "a refused question reads no call"
    );
}

#[tokio::test]
async fn a_status_read_of_a_call_no_party_may_have_is_not_found() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_look_up(Err(CallRefused::NotFound { call_id }));

    let refusal = node
        .service()
        .get_call(
            authenticated(GetCallRequest {
                call_id: call_id.to_string(),
                include_result: false,
                on_behalf_of: String::new(),
            })
            .await,
        )
        .await
        .expect_err("an unknown call is refused");

    assert_eq!(refusal.code(), Code::NotFound);
    assert_eq!(refusal.message(), "unknown call");
}

#[tokio::test]
async fn a_cancel_answers_where_the_call_stands_after_it() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_cancel(Ok(cancel_stopping(call_id)))
        .will_look_up_after_cancel(Ok(CancelAnswer::Status(running())));

    let answer = node
        .service()
        .cancel(
            authenticated(CancelRequest {
                selector: Some(cancel_request::Selector::CallId(call_id.to_string())),
                reason: "no longer needed".to_owned(),
                on_behalf_of: String::new(),
            })
            .await,
        )
        .await
        .expect("a cancelled call has a status")
        .into_inner();

    assert_eq!(
        answer.status.expect("a status").state,
        i32::from(WireState::Running)
    );
    assert_eq!(
        node.asked().cancelled,
        vec![(
            CLIENT.to_owned(),
            call_id,
            CancelReason::try_from("no longer needed").expect("a reason")
        )]
    );
}

#[tokio::test]
async fn a_cancel_a_party_was_allowed_is_answered_with_the_status_of_the_call_where_a_status_read_of_it_is_not_found()
 {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_cancel(Ok(cancel_stopping(call_id)))
        .will_look_up(Err(CallRefused::NotFound { call_id }))
        .will_look_up_after_cancel(Ok(CancelAnswer::Status(running())));

    let answer = node
        .service()
        .cancel(
            authenticated(CancelRequest {
                selector: Some(cancel_request::Selector::CallId(call_id.to_string())),
                reason: "no longer needed".to_owned(),
                on_behalf_of: String::new(),
            })
            .await,
        )
        .await
        .expect("a cancel the party was allowed to make is answered with the call's status")
        .into_inner();

    assert_eq!(
        answer.status.expect("a status").state,
        i32::from(WireState::Running)
    );
    assert_eq!(
        node.asked().looked_up,
        Vec::new(),
        "the attach rule is not applied"
    );
    assert_eq!(
        node.asked().looked_up_after_cancel,
        vec![(CLIENT.to_owned(), call_id)]
    );
}

#[tokio::test]
async fn a_cancel_of_a_call_the_listener_hides_is_still_answered_not_found_after_the_cancel() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_cancel(Ok(cancel_stopping(call_id)))
        .will_look_up_after_cancel(Err(CallRefused::NotFound { call_id }));

    let refusal = node
        .service()
        .cancel(
            authenticated(CancelRequest {
                selector: Some(cancel_request::Selector::CallId(call_id.to_string())),
                reason: "no longer needed".to_owned(),
                on_behalf_of: String::new(),
            })
            .await,
        )
        .await
        .expect_err("the listener does not expose the call");

    assert_eq!(refusal.code(), Code::NotFound);
    assert_eq!(refusal.message(), "unknown call");
}

#[tokio::test]
async fn a_cancel_of_a_finished_call_answers_the_outcome_it_kept() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_cancel(Ok(cancel_finished(call_id, ok_outcome())))
        .will_look_up_after_cancel(Ok(CancelAnswer::Status(finished())));

    let answer = node
        .service()
        .cancel(
            authenticated(CancelRequest {
                selector: Some(cancel_request::Selector::CallId(call_id.to_string())),
                reason: String::new(),
                on_behalf_of: String::new(),
            })
            .await,
        )
        .await
        .expect("a finished call has a status")
        .into_inner();

    let status = answer.status.expect("a status");
    assert_eq!(status.state, i32::from(WireState::Completed));
    assert_eq!(status.outcome, Some(ok_outcome()));
}

#[tokio::test]
async fn a_cancel_of_a_call_no_party_may_have_is_not_found() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_cancel(Ok(CancelResult::NotFound));

    let refusal = node
        .service()
        .cancel(
            authenticated(CancelRequest {
                selector: Some(cancel_request::Selector::CallId(call_id.to_string())),
                reason: String::new(),
                on_behalf_of: String::new(),
            })
            .await,
        )
        .await
        .expect_err("an unknown call is refused");

    assert_eq!(refusal.code(), Code::NotFound);
    assert_eq!(refusal.message(), "unknown call");
}

#[tokio::test]
async fn a_cancel_that_names_no_call_is_refused() {
    let node = FakeNode::new();

    let refusal = node
        .service()
        .cancel(
            authenticated(CancelRequest {
                selector: None,
                reason: String::new(),
                on_behalf_of: String::new(),
            })
            .await,
        )
        .await
        .expect_err("a cancel without a selector is refused");

    assert_eq!(refusal.code(), Code::InvalidArgument);
    assert_eq!(refusal.message(), "the cancel request names no call");
    assert!(
        node.asked().cancelled.is_empty(),
        "a refused request cancels nothing"
    );
}

#[tokio::test]
async fn a_cancel_that_names_no_call_id_is_refused() {
    let node = FakeNode::new();

    let refusal = node
        .service()
        .cancel(
            authenticated(CancelRequest {
                selector: Some(cancel_request::Selector::CallId("not-a-call-id".to_owned())),
                reason: String::new(),
                on_behalf_of: String::new(),
            })
            .await,
        )
        .await
        .expect_err("a malformed call id is refused");

    assert_eq!(refusal.code(), Code::InvalidArgument);
    assert_eq!(
        refusal.message(),
        "the frame names no call: identifier must start with `c_`"
    );
    assert!(
        node.asked().cancelled.is_empty(),
        "a refused request cancels nothing"
    );
}

#[tokio::test]
async fn a_cancel_whose_reason_a_call_cannot_keep_is_refused() {
    let call_id = CallId::generate();
    let node = FakeNode::new();

    let refusal = node
        .service()
        .cancel(
            authenticated(CancelRequest {
                selector: Some(cancel_request::Selector::CallId(call_id.to_string())),
                reason: "x".repeat(CancelReason::MAX_CHARACTERS + 1),
                on_behalf_of: String::new(),
            })
            .await,
        )
        .await
        .expect_err("a reason that long is refused");

    assert_eq!(refusal.code(), Code::InvalidArgument);
    assert_eq!(
        refusal.message(),
        "the cancel reason is not one a call keeps: a cancel reason has 257 characters, more than 256"
    );
    assert!(
        node.asked().cancelled.is_empty(),
        "a refused request cancels nothing"
    );
}

#[tokio::test]
async fn a_cancel_without_a_token_is_unauthenticated_and_cancels_nothing() {
    let node = FakeNode::new();

    let refusal = node
        .service()
        .cancel(Request::new(CancelRequest {
            selector: Some(cancel_request::Selector::CallId(
                CallId::generate().to_string(),
            )),
            reason: String::new(),
            on_behalf_of: String::new(),
        }))
        .await
        .expect_err("an rpc without a token is refused");

    assert_eq!(refusal.code(), Code::Unauthenticated);
    assert!(
        node.asked().cancelled.is_empty(),
        "a refused request cancels nothing"
    );
}

#[tokio::test]
async fn a_status_read_asks_for_the_call_on_the_listener_it_arrived_on() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_look_up(Err(CallRefused::NotFound { call_id }));

    node.service()
        .get_call(
            authenticated(GetCallRequest {
                call_id: call_id.to_string(),
                include_result: false,
                on_behalf_of: String::new(),
            })
            .await,
        )
        .await
        .expect_err("an unknown call is refused");

    assert_eq!(node.asked().listeners_of_named_calls, ["internal"]);
}

#[tokio::test]
async fn a_cancel_by_call_id_and_the_status_read_after_it_name_the_listener_it_arrived_on() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_cancel(Ok(cancel_stopping(call_id)))
        .will_look_up_after_cancel(Ok(CancelAnswer::Status(running())));

    node.service()
        .cancel(
            authenticated(CancelRequest {
                selector: Some(cancel_request::Selector::CallId(call_id.to_string())),
                reason: "no longer needed".to_owned(),
                on_behalf_of: String::new(),
            })
            .await,
        )
        .await
        .expect("a cancelled call has a status");

    assert_eq!(
        node.asked().listeners_of_named_calls,
        ["internal", "internal"]
    );
}

fn metadata_listing(values: &[&str]) -> MetadataMap {
    let mut metadata = MetadataMap::new();
    for value in values {
        metadata.append(
            "ostrel-capabilities",
            value.parse().expect("a header value"),
        );
    }
    metadata
}

#[test]
fn a_caller_is_sent_progress_only_if_a_capabilities_header_lists_it_whole() {
    for (listed, expected) in [
        (vec!["progress"], ProgressFrames::Wanted),
        (vec!["attach, progress"], ProgressFrames::Wanted),
        (vec!["attach", "progress"], ProgressFrames::Wanted),
        (vec!["broadcast"], ProgressFrames::Declined),
        (vec!["progressive"], ProgressFrames::Declined),
        (vec![""], ProgressFrames::Declined),
        (vec![], ProgressFrames::Declined),
    ] {
        assert_eq!(
            GatewayService::progress_frames(&metadata_listing(&listed)),
            expected,
            "{listed:?}"
        );
    }
}

#[test]
fn a_caller_lists_streams_only_if_a_capabilities_header_lists_it_whole() {
    for (listed, expected) in [
        (vec!["streams"], StreamsCapability::Listed),
        (vec!["attach, streams"], StreamsCapability::Listed),
        (vec!["attach", "streams"], StreamsCapability::Listed),
        (vec!["attach,streams,progress"], StreamsCapability::Listed),
        (vec!["stream"], StreamsCapability::NotListed),
        (vec!["streamsx"], StreamsCapability::NotListed),
        (vec!["Streams"], StreamsCapability::NotListed),
        (vec!["progress", "broadcast"], StreamsCapability::NotListed),
        (vec![""], StreamsCapability::NotListed),
        (vec![], StreamsCapability::NotListed),
    ] {
        assert_eq!(
            GatewayService::streams(&metadata_listing(&listed)),
            expected,
            "{listed:?}"
        );
    }
}

#[test]
fn a_header_whose_bytes_are_not_text_lists_no_streams() {
    let mut headers = tonic::codegen::http::HeaderMap::new();
    headers.append(
        "ostrel-capabilities",
        tonic::codegen::http::HeaderValue::from_bytes(&[0xff, 0xfe]).expect("a header value"),
    );
    let metadata = MetadataMap::from_headers(headers);

    assert_eq!(
        GatewayService::streams(&metadata),
        StreamsCapability::NotListed
    );
}

#[test]
fn listing_progress_does_not_list_broadcast_and_the_other_way_round() {
    let progress = metadata_listing(&["progress"]);
    let broadcast = metadata_listing(&["broadcast"]);

    assert_eq!(
        GatewayService::branch_frames(&progress),
        BranchFrames::Declined
    );
    assert_eq!(
        GatewayService::progress_frames(&broadcast),
        ProgressFrames::Declined
    );
}

#[tokio::test]
async fn a_cancel_of_a_running_call_a_party_may_not_attach_to_answers_its_state_alone() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_cancel(Ok(cancel_stopping(call_id)))
        .will_look_up_after_cancel(Ok(CancelAnswer::Standing(Standing {
            state: CallState::Running,
            cancel_requested: true,
            ended: None,
        })));

    let answer = node
        .service()
        .cancel(
            authenticated(CancelRequest {
                selector: Some(cancel_request::Selector::CallId(call_id.to_string())),
                reason: "no longer needed".to_owned(),
                on_behalf_of: String::new(),
            })
            .await,
        )
        .await
        .expect("a cancelled call has a status")
        .into_inner();

    assert_eq!(
        answer.status,
        Some(CallStatus {
            call_id: call_id.to_string(),
            state: i32::from(WireState::Running),
            cancel_requested: true,
            ..CallStatus::default()
        })
    );
}

#[tokio::test]
async fn a_cancel_of_a_finished_call_a_party_may_not_attach_to_answers_how_it_ended_alone() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_cancel(Ok(cancel_finished(call_id, ok_outcome())))
        .will_look_up_after_cancel(Ok(CancelAnswer::Standing(Standing {
            state: CallState::Completed,
            cancel_requested: false,
            ended: Some(OutcomeCode::Ok),
        })));

    let answer = node
        .service()
        .cancel(
            authenticated(CancelRequest {
                selector: Some(cancel_request::Selector::CallId(call_id.to_string())),
                reason: String::new(),
                on_behalf_of: String::new(),
            })
            .await,
        )
        .await
        .expect("a finished call has a status")
        .into_inner();

    assert_eq!(
        answer.status,
        Some(CallStatus {
            call_id: call_id.to_string(),
            state: i32::from(WireState::Completed),
            outcome: Some(Outcome {
                code: i32::from(OutcomeCode::Ok),
                call_id: call_id.to_string(),
                ..Outcome::default()
            }),
            ..CallStatus::default()
        })
    );
}

const SMALL_LISTENER: u64 = 4 * 1024;

/// A finished Broadcast of two branches that each answered 3 KiB: together over a listener of 4 KiB.
fn finished_broadcast_over_a_small_listener() -> CallLookup {
    let branch = |group: &str| ostrel_gateway_proto::ostrel::gateway::v1::BranchResult {
        group: group.to_owned(),
        outcome: Some(ok_outcome()),
        payload: vec![7; 3 * 1024],
    };
    CallLookup::Finished {
        op: op(),
        cancel_requested: false,
        finished: Finished {
            outcome: ok_outcome(),
            response: Vec::new().into(),
            branches: vec![branch("east"), branch("west")],
        },
    }
}

fn small_service(node: &FakeNode) -> GatewayService {
    node.service_authenticating(authentication_limited_to(
        ostrel_config::ByteSize::from_bytes(SMALL_LISTENER),
    ))
}

fn assert_told_too_large(status: &CallStatus) {
    assert!(
        prost::Message::encoded_len(status) <= usize::try_from(SMALL_LISTENER).expect("fits"),
        "the status fits the largest message of the listener: {} bytes",
        prost::Message::encoded_len(status)
    );
    let outcome = status.outcome.as_ref().expect("an outcome");
    assert_eq!(
        (outcome.code(), outcome.detail_code.as_str()),
        (OutcomeCode::ResponderFailed, "PAYLOAD_TOO_LARGE")
    );
    assert_eq!(
        status
            .branches
            .iter()
            .map(|branch| (branch.group.as_str(), branch.payload.len()))
            .collect::<Vec<_>>(),
        vec![("east", 0), ("west", 0)],
        "each branch keeps its outcome and tells no payload"
    );
}

#[tokio::test]
async fn a_status_read_of_a_broadcast_whose_branches_together_pass_the_largest_message_tells_how_it_ended_and_not_the_branches()
 {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_look_up(Ok(finished_broadcast_over_a_small_listener()));

    let status = small_service(&node)
        .get_call(
            authenticated(GetCallRequest {
                call_id: call_id.to_string(),
                include_result: true,
                on_behalf_of: String::new(),
            })
            .await,
        )
        .await
        .expect("the status is answered")
        .into_inner();

    assert_told_too_large(&status);
}

#[tokio::test]
async fn a_cancel_of_a_broadcast_whose_branches_together_pass_the_largest_message_answers_how_it_ended_and_not_the_branches()
 {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_cancel(Ok(cancel_stopping(call_id)))
        .will_look_up_after_cancel(Ok(CancelAnswer::Status(
            finished_broadcast_over_a_small_listener(),
        )));

    let answer = small_service(&node)
        .cancel(
            authenticated(CancelRequest {
                selector: Some(cancel_request::Selector::CallId(call_id.to_string())),
                reason: "no longer needed".to_owned(),
                on_behalf_of: String::new(),
            })
            .await,
        )
        .await
        .expect("the cancel is answered")
        .into_inner();

    assert_told_too_large(&answer.status.expect("a status"));
}
