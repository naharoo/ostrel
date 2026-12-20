use std::time::Duration;

use ostrel_core::admission::idempotency_key::{IdempotencyKey, KeyError};
use ostrel_core::admission::rejection::Rejection;
use ostrel_core::attachments::{CallLookup, CallState, CancelAnswer, InProgress, Standing};
use ostrel_core::cancellation::{CancelReason, CancelResult, KeyCancelRefused};
use ostrel_gateway_proto::identifiers::{CallId, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    CallState as WireState, CallStatus, CancelRequest, KeySelector, Outcome, OutcomeCode,
    cancel_request,
};
use tonic::codegen::http::HeaderValue;
use tonic::metadata::MetadataMap;
use tonic::{Code, Request, Status};

use super::super::*;
use crate::gateway::test_support::{
    FakeNode, authenticated_client, bearer_metadata, calling_client, cancel_finished,
    cancel_stopping, deadline, ok_outcome,
};

const OP: &str = "acme.orders.v1.Orders/Create";
const KEY: &str = "order-17";
const LISTENER: &str = "internal";

fn op() -> OpId {
    OP.parse().expect("an op id")
}

fn running() -> CallLookup {
    CallLookup::InProgress {
        op: op(),
        progress: InProgress {
            state: CallState::Running,
            deadline: deadline(),
            timeout: Duration::from_secs(30),
            cancel_requested: true,
            progress: None,
            pending_outcome: None,
            pending_branches: Vec::new(),
            attempts: 0,
        },
    }
}

fn reason() -> CancelReason {
    CancelReason::try_from("no longer needed").expect("a reason")
}

fn by_key(op: &str, key: &str) -> CancelRequest {
    CancelRequest {
        selector: Some(cancel_request::Selector::Key(KeySelector {
            op: op.to_owned(),
            idempotency_key: key.to_owned(),
        })),
        reason: "no longer needed".to_owned(),
        on_behalf_of: String::new(),
    }
}

async fn asking(message: CancelRequest, capabilities: &str) -> Request<CancelRequest> {
    let mut request = Request::new(message);
    *request.metadata_mut() = bearer_metadata().await;
    request.metadata_mut().insert(
        "ostrel-capabilities",
        capabilities.parse().expect("a metadata value"),
    );
    request
}

async fn cancel_by_key(node: &FakeNode, message: CancelRequest) -> Result<CallStatus, Status> {
    node.service()
        .cancel(asking(message, "attach,cancel_by_key,moved").await)
        .await
        .map(|answer| answer.into_inner().status.expect("a status"))
}

#[tokio::test]
async fn a_cancel_by_key_stops_the_call_the_key_names_and_answers_with_its_call_id() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_cancel_by_key(Ok(cancel_stopping(call_id)))
        .will_look_up_after_cancel(Ok(CancelAnswer::Status(running())));

    let status = cancel_by_key(&node, by_key(OP, KEY))
        .await
        .expect("the call was cancelled");

    assert_eq!(status.call_id, call_id.to_string());
    assert_eq!(status.op, OP);
    assert_eq!(status.state, i32::from(WireState::Running));
    assert!(status.cancel_requested);
    assert_eq!(
        node.asked().cancelled_by_key,
        vec![(
            calling_client(),
            LISTENER.to_owned(),
            op(),
            KEY.to_owned(),
            reason()
        )]
    );
    assert!(
        node.asked().cancelled.is_empty(),
        "a key selector never cancels by call id"
    );
    assert_eq!(
        node.asked().looked_up_after_cancel,
        vec![(calling_client().client.id, call_id)],
        "the answer is the status of the call id the key named"
    );
    assert_eq!(
        node.asked().looked_up,
        Vec::new(),
        "and it is not read under the attach rule"
    );
}

#[tokio::test]
async fn a_cancel_by_key_of_a_call_that_finished_answers_its_outcome() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_cancel_by_key(Ok(cancel_finished(call_id, ok_outcome())))
        .will_look_up_after_cancel(Ok(CancelAnswer::Status(CallLookup::Finished {
            op: op(),
            cancel_requested: false,
            finished: ostrel_core::attachments::Finished {
                outcome: ok_outcome(),
                response: "the response".into(),
                branches: Vec::new(),
            },
        })));

    let status = cancel_by_key(&node, by_key(OP, KEY))
        .await
        .expect("a finished call has a status");

    assert_eq!(status.call_id, call_id.to_string());
    assert_eq!(status.state, i32::from(WireState::Completed));
    assert_eq!(
        status.outcome.expect("an outcome").code,
        i32::from(OutcomeCode::Ok)
    );
}

#[tokio::test]
async fn no_call_under_the_key_is_not_found_and_says_nothing_of_other_scopes() {
    let node = FakeNode::new();
    node.will_cancel_by_key(Ok(CancelResult::NotFound));

    let refusal = cancel_by_key(&node, by_key(OP, KEY))
        .await
        .expect_err("no call holds the key");

    assert_eq!(refusal.code(), Code::NotFound);
    assert_eq!(refusal.message(), "unknown call");
    assert!(
        node.asked().looked_up.is_empty(),
        "no call id is known to read"
    );
}

#[tokio::test]
async fn every_refusal_of_the_core_has_the_status_the_spec_gives_it() {
    let key_error = IdempotencyKey::parse("").expect_err("an empty key");
    assert_eq!(key_error, KeyError::Empty);
    let cases = [
        (
            KeyCancelRefused::InvalidKey(KeyError::Empty),
            Code::InvalidArgument,
            "the idempotency key is empty",
        ),
        (
            KeyCancelRefused::AnonymousParty,
            Code::PermissionDenied,
            "permission denied",
        ),
        (
            KeyCancelRefused::Op(Rejection::UnknownOp),
            Code::NotFound,
            "unknown op",
        ),
        (
            KeyCancelRefused::Op(Rejection::OpNotExposed),
            Code::NotFound,
            "unknown op",
        ),
        (
            KeyCancelRefused::ScopeUnresolved,
            Code::InvalidArgument,
            "the party's dedup scope could not be resolved",
        ),
    ];
    for (refused, code, message) in cases {
        let node = FakeNode::new();
        node.will_cancel_by_key(Err(refused));

        let refusal = cancel_by_key(&node, by_key(OP, KEY))
            .await
            .expect_err("the core refused");

        assert_eq!((refusal.code(), refusal.message()), (code, message));
    }
}

#[tokio::test]
async fn a_refusal_of_the_op_that_carries_a_detail_code_keeps_it_in_the_status() {
    let node = FakeNode::new();
    node.will_cancel_by_key(Err(KeyCancelRefused::Op(Rejection::UserAuthNotAccepted)));

    let refusal = cancel_by_key(&node, by_key(OP, KEY))
        .await
        .expect_err("the core refused");

    assert_eq!(refusal.code(), Code::Unauthenticated);
    assert_eq!(
        refusal
            .metadata()
            .get("ostrel-detail-code")
            .map(|code| code.to_str().expect("text")),
        Some("USER_AUTH_NOT_ACCEPTED")
    );
}

#[tokio::test]
async fn a_backend_that_failed_answers_internal_without_its_cause() {
    let node = FakeNode::new();
    node.will_cancel_by_key(Err(KeyCancelRefused::Backend(
        ostrel_core::responders::BackendError::Internal {
            source: "secret cause".into(),
        },
    )));

    let refusal = cancel_by_key(&node, by_key(OP, KEY))
        .await
        .expect_err("the backend failed");

    assert_eq!(refusal.code(), Code::Internal);
    assert_eq!(refusal.message(), "internal error");
}

#[tokio::test]
async fn an_empty_op_or_an_op_that_is_not_an_op_id_is_refused_before_the_core_is_asked() {
    for op in ["", "not an op"] {
        let node = FakeNode::new();

        let refusal = cancel_by_key(&node, by_key(op, KEY))
            .await
            .expect_err("no op names no call");

        assert_eq!(refusal.code(), Code::InvalidArgument, "op {op:?}");
        assert!(
            refusal
                .message()
                .starts_with("the op of a key selector is not an op id: "),
            "op {op:?}: {}",
            refusal.message()
        );
        assert_eq!(node.asked().cancelled_by_key, Vec::new(), "op {op:?}");
    }
}

#[tokio::test]
async fn an_empty_key_is_the_cores_to_refuse() {
    let node = FakeNode::new();
    node.will_cancel_by_key(Err(KeyCancelRefused::InvalidKey(KeyError::Empty)));

    let refusal = cancel_by_key(&node, by_key(OP, ""))
        .await
        .expect_err("an empty key names no call");

    assert_eq!(refusal.code(), Code::InvalidArgument);
    assert_eq!(
        node.asked().cancelled_by_key,
        vec![(
            calling_client(),
            LISTENER.to_owned(),
            op(),
            String::new(),
            reason()
        )]
    );
}

#[tokio::test]
async fn a_reason_that_is_not_one_is_refused_before_the_core_is_asked() {
    let node = FakeNode::new();
    let mut message = by_key(OP, KEY);
    message.reason = "x".repeat(257);

    let refusal = cancel_by_key(&node, message)
        .await
        .expect_err("the reason is too long");

    assert_eq!(refusal.code(), Code::InvalidArgument);
    assert_eq!(node.asked().cancelled_by_key, Vec::new());
}

#[tokio::test]
async fn a_caller_that_does_not_list_cancel_by_key_is_not_served_it() {
    for capabilities in ["", "attach,moved,progress"] {
        let node = FakeNode::new();

        let refusal = node
            .service()
            .cancel(asking(by_key(OP, KEY), capabilities).await)
            .await
            .expect_err("the capability is not listed");

        assert_eq!(refusal.code(), Code::Unimplemented, "{capabilities:?}");
        assert_eq!(
            refusal.message(),
            "a cancel by idempotency key needs the cancel_by_key capability",
            "{capabilities:?}"
        );
        assert_eq!(node.asked().cancelled_by_key, Vec::new());
    }
}

#[tokio::test]
async fn a_call_id_selector_needs_no_capability() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_cancel(Ok(cancel_stopping(call_id)))
        .will_look_up_after_cancel(Ok(CancelAnswer::Status(running())));
    let message = CancelRequest {
        selector: Some(cancel_request::Selector::CallId(call_id.to_string())),
        reason: String::new(),
        on_behalf_of: String::new(),
    };

    node.service()
        .cancel(asking(message, "").await)
        .await
        .expect("a cancel by call id is served");

    assert_eq!(node.asked().cancelled.len(), 1);
    assert_eq!(node.asked().cancelled_by_key, Vec::new());
}

#[tokio::test]
async fn the_party_a_cancel_by_key_is_given_is_the_one_the_rpc_authenticated() {
    let node = FakeNode::new();
    node.will_cancel_by_key(Ok(CancelResult::NotFound));

    cancel_by_key(&node, by_key(OP, KEY))
        .await
        .expect_err("no call holds the key");

    let asked = node.asked().cancelled_by_key.clone();
    let authenticated = authenticated_client().await;
    assert_eq!(asked.len(), 1);
    assert_eq!(Some(&asked[0].0), authenticated.caller());
}

#[tokio::test]
async fn a_cancel_by_key_on_behalf_of_a_user_is_refused_where_the_node_trusts_no_user_issuer() {
    let node = FakeNode::new();
    let mut message = by_key(OP, KEY);
    message.on_behalf_of = "a.user.jwt".to_owned();

    let refusal = cancel_by_key(&node, message)
        .await
        .expect_err("a user token is refused");

    assert_eq!(refusal.code(), Code::Unauthenticated);
    assert_eq!(refusal.message(), "the user token is not valid");
    assert_eq!(node.asked().cancelled_by_key, Vec::new());
}

/// A cancel by key whose RPC carries one `ostrel-capabilities` header per entry of `values`, as raw bytes.
async fn asking_with_headers(values: &[&[u8]]) -> Request<CancelRequest> {
    let mut headers = bearer_metadata().await.into_headers();
    for value in values {
        headers.append(
            "ostrel-capabilities",
            HeaderValue::from_bytes(value).expect("a header value"),
        );
    }
    let mut request = Request::new(by_key(OP, KEY));
    *request.metadata_mut() = MetadataMap::from_headers(headers);
    request
}

async fn served_with_headers(values: &[&[u8]]) -> bool {
    let node = FakeNode::new();
    node.will_cancel_by_key(Ok(CancelResult::NotFound));

    let refusal = node
        .service()
        .cancel(asking_with_headers(values).await)
        .await
        .expect_err("no call holds the key, or the capability is not listed");

    let served = refusal.code() == Code::NotFound;
    if served {
        assert_eq!(refusal.message(), "unknown call");
        assert_eq!(node.asked().cancelled_by_key.len(), 1);
    } else {
        assert_eq!(refusal.code(), Code::Unimplemented, "{}", refusal.message());
        assert_eq!(node.asked().cancelled_by_key, Vec::new());
    }
    served
}

#[tokio::test]
async fn a_cancel_by_key_is_served_to_a_caller_whose_capabilities_name_it_exactly() {
    let cases: [(&str, &[&[u8]]); 11] = [
        ("alone", &[b"cancel_by_key"]),
        ("with spaces around it", &[b" cancel_by_key "]),
        ("after another name", &[b"attach, cancel_by_key"]),
        ("before another name", &[b"cancel_by_key,moved"]),
        ("beside an unknown name", &[b"a_future_thing,cancel_by_key"]),
        ("after an empty element", &[b",cancel_by_key"]),
        ("before an empty element", &[b"cancel_by_key,"]),
        ("listed twice", &[b"cancel_by_key,cancel_by_key"]),
        ("in the second header value", &[b"attach", b"cancel_by_key"]),
        ("in the first header value", &[b"cancel_by_key", b"attach"]),
        (
            "beside a header value that is not text",
            &[b"\xff\xfe", b"cancel_by_key"],
        ),
    ];

    for (what, values) in cases {
        assert!(served_with_headers(values).await, "{what}");
    }
}

#[tokio::test]
async fn a_cancel_by_key_is_not_served_to_a_caller_whose_capabilities_do_not_name_it_exactly() {
    let cases: [(&str, &[&[u8]]); 9] = [
        ("no header", &[]),
        ("an empty header", &[b""]),
        ("only empty elements", &[b",,"]),
        ("a name that contains it", &[b"xcancel_by_key"]),
        ("a name it is the prefix of", &[b"cancel_by_key_v2"]),
        ("another case", &[b"Cancel_By_Key"]),
        ("upper case", &[b"CANCEL_BY_KEY"]),
        ("a value that is not text", &[b"cancel_by_key\xff"]),
        ("a space inside the name", &[b"cancel by_key"]),
    ];

    for (what, values) in cases {
        assert!(!served_with_headers(values).await, "{what}");
    }
}

#[tokio::test]
async fn a_cancel_by_key_of_a_running_call_a_party_may_not_attach_to_answers_its_state_alone() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_cancel_by_key(Ok(cancel_stopping(call_id)))
        .will_look_up_after_cancel(Ok(CancelAnswer::Standing(Standing {
            state: CallState::Running,
            cancel_requested: true,
            ended: None,
        })));

    let status = cancel_by_key(&node, by_key(OP, KEY))
        .await
        .expect("the call was cancelled");

    assert_eq!(
        status,
        CallStatus {
            call_id: call_id.to_string(),
            state: i32::from(WireState::Running),
            cancel_requested: true,
            ..CallStatus::default()
        }
    );
}

#[tokio::test]
async fn a_cancel_by_key_of_a_finished_call_a_party_may_not_attach_to_answers_how_it_ended_alone() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_cancel_by_key(Ok(cancel_finished(call_id, ok_outcome())))
        .will_look_up_after_cancel(Ok(CancelAnswer::Standing(Standing {
            state: CallState::Completed,
            cancel_requested: false,
            ended: Some(OutcomeCode::Ok),
        })));

    let status = cancel_by_key(&node, by_key(OP, KEY))
        .await
        .expect("a finished call has a status");

    assert_eq!(
        status,
        CallStatus {
            call_id: call_id.to_string(),
            state: i32::from(WireState::Completed),
            outcome: Some(Outcome {
                code: i32::from(OutcomeCode::Ok),
                call_id: call_id.to_string(),
                ..Outcome::default()
            }),
            ..CallStatus::default()
        }
    );
}
