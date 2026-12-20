//! A call of an op that streams is attached to by no one: `Attach` over gRPC, the status and the events of the call
//! over HTTP and `GetCall` each refuse it as an unsupported exchange pattern, and the call goes on running
//! untouched. Once it finished, its status is read over both and a cancel of it answers the outcome it ended with.

use ostrel_e2e::descriptors::Contract;
use ostrel_e2e::raw_client::{RawClient, RawError, call_header};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    CallState, CancelRequest, Executed as WireExecuted, GetCallRequest, OutcomeCode as WireCode,
    RejectReason, cancel_request,
};
use serde_json::json;
use tonic::Code;

use crate::http_support::{Request, Web, client_token, http_listener, web_url};
use crate::session::result_frame;
use crate::stream_capability::{CALLER_WITH_STREAMS, CHAT, UPLOAD, WATCH, streaming_billing};
use crate::stream_invocation::{header_frame, invocation_of, item, serving};
use crate::support::{
    BILLING_PACKAGE, Test, accepted_call_id, attach_header_frame, cluster_with, final_of,
    on_a_manual_clock, triple, with_tokens_out_of_reach_of_the_clock,
};

/// The mutation that fails it: `ensure_attachable` lets a call of an op that streams through, so the attach
/// and the follow of the call are answered as a call that streams is never answered.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_of_an_op_that_streams_is_attached_to_by_no_edge_and_goes_on_running() -> Test {
    let mut options = on_a_manual_clock(1);
    options.extra.more_listeners = vec![http_listener(&Web::of_clients())];
    let cluster = cluster_with(with_tokens_out_of_reach_of_the_clock(options)).await?;
    let contract = streaming_billing()?;
    let pushed = cluster
        .push_everywhere(0, BILLING_PACKAGE, &contract.descriptor_set)
        .await?;
    assert_eq!(pushed.status, 200, "{:?}", pushed.body);
    let raw = cluster.raw_client(0).await?;
    let url = web_url(&cluster)?;
    let token = client_token(&cluster).await?;

    for op in [WATCH, UPLOAD, CHAT] {
        Box::pin(
            a_call_of_the_op_is_refused_everywhere_and_ends_as_it_was_served(
                op, &raw, &contract, &url, &token,
            ),
        )
        .await?;
    }
    Ok(())
}

/// What a caller meets of the call of `op`, whose Responder holds it until the end of the scenario.
async fn a_call_of_the_op_is_refused_everywhere_and_ends_as_it_was_served(
    op: &str,
    raw: &RawClient,
    contract: &Contract,
    url: &str,
    token: &str,
) -> Test {
    let mut session = serving(raw, contract, op).await?;
    let mut call = raw.invoke_listing(CALLER_WITH_STREAMS);
    call.send(header_frame(call_header(op, item(op)))).await?;
    let call_id = accepted_call_id(&mut call).await?;
    let invocation = invocation_of(&mut session).await?;
    let attempt = invocation.r#ref.ok_or("the invocation names no attempt")?;

    let mut attaching = raw.attach();
    attaching.send(attach_header_frame(call_id)).await?;
    let attached = final_of(&mut attaching).await?;
    let followed = Request::get(&format!("{url}/v1/calls/{call_id}/events"))
        .bearer(token)
        .header("accept", "text/event-stream")
        .send()
        .await?;
    let status_read = Request::get(&format!("{url}/v1/calls/{call_id}"))
        .bearer(token)
        .send()
        .await?;
    let read = raw
        .get_call(GetCallRequest {
            call_id: call_id.to_string(),
            include_result: true,
            on_behalf_of: String::new(),
        })
        .await;

    let outcome = attached
        .outcome
        .as_ref()
        .ok_or("the final of the attach has no outcome")?;
    assert_eq!(
        (
            triple(outcome),
            outcome.reject_reason(),
            outcome.detail.as_str(),
            outcome.call_id.as_str(),
            attached.payload.as_slice()
        ),
        (
            (WireCode::Rejected, WireExecuted::No, "PATTERN_UNSUPPORTED"),
            RejectReason::Unsupported,
            "only a call of a request-response op can be attached to",
            call_id.to_string().as_str(),
            &[][..]
        ),
        "{op}: the attach"
    );
    assert_eq!(followed.status, 400, "{op}: {followed:?}");
    let refused_as_streaming = the_problem_of_a_call_that_streams(&call_id.to_string());
    assert_eq!(
        followed.json()?,
        refused_as_streaming,
        "{op}: the events of the call"
    );
    assert_eq!(status_read.status, 400, "{op}: {status_read:?}");
    assert_eq!(
        status_read.json()?,
        refused_as_streaming,
        "{op}: the status of the call"
    );
    let Err(RawError::Status(refused)) = read else {
        return Err(format!("{op}: the read of the call was answered: {read:?}").into());
    };
    assert_eq!(
        (refused.code(), refused.message()),
        (
            Code::Unimplemented,
            "only a call of a request-response op can be attached to"
        ),
        "{op}: the read of the call"
    );
    assert_eq!(
        refused
            .metadata()
            .get("ostrel-detail-code")
            .and_then(|code| code.to_str().ok()),
        Some("PATTERN_UNSUPPORTED"),
        "{op}: the read of the call names its detail code"
    );

    session.send(result_frame(&attempt, op)).await?;
    let done = final_of(&mut call).await?;
    let done = done.outcome.ok_or("the final of the call has no outcome")?;
    assert_eq!(
        triple(&done),
        (WireCode::Ok, WireExecuted::Yes, ""),
        "{op}: the call ran to its end"
    );
    a_status_read_of_a_call_that_finished_answers_its_end(op, raw, url, token, call_id).await?;
    a_cancel_of_a_call_that_finished_answers_its_end(op, raw, call_id).await
}

/// The status of a call that streamed and finished is its outcome and no item, over gRPC and over HTTP, where the
/// same read of the call while it ran was refused.
async fn a_status_read_of_a_call_that_finished_answers_its_end(
    op: &str,
    raw: &RawClient,
    url: &str,
    token: &str,
    call_id: impl std::fmt::Display,
) -> Test {
    let read = raw
        .get_call(GetCallRequest {
            call_id: call_id.to_string(),
            include_result: true,
            on_behalf_of: String::new(),
        })
        .await?;
    let ended = read
        .outcome
        .as_ref()
        .ok_or("the status of a finished call has no outcome")?;
    assert_eq!(
        (read.state(), triple(ended), read.payload.is_empty()),
        (
            CallState::Completed,
            (WireCode::Ok, WireExecuted::Yes, ""),
            true
        ),
        "{op}: GetCall of a call that finished answers its outcome and no item"
    );
    let over_http = Request::get(&format!("{url}/v1/calls/{call_id}"))
        .bearer(token)
        .send()
        .await?;
    assert_eq!(over_http.status, 200, "{op}: {over_http:?}");
    let body = over_http.json()?;
    assert_eq!(
        (
            body.get("state").and_then(serde_json::Value::as_str),
            body.get("outcome")
                .and_then(|outcome| outcome.get("code"))
                .and_then(serde_json::Value::as_str)
        ),
        (Some("COMPLETED"), Some("OK")),
        "{op}: the status of a call that finished over HTTP: {body}"
    );
    Ok(())
}

/// A cancel of the call after it ended asks the call no more than a cancel of any finished call does.
async fn a_cancel_of_a_call_that_finished_answers_its_end(
    op: &str,
    raw: &RawClient,
    call_id: impl std::fmt::Display,
) -> Test {
    let cancelled = raw
        .cancel(CancelRequest {
            selector: Some(cancel_request::Selector::CallId(call_id.to_string())),
            reason: "too late".to_owned(),
            on_behalf_of: String::new(),
        })
        .await?
        .status
        .ok_or("the cancel answers no status")?;
    let ended = cancelled
        .outcome
        .as_ref()
        .ok_or("the cancel of a finished call answers no outcome")?;
    assert_eq!(
        (cancelled.state(), triple(ended)),
        (CallState::Completed, (WireCode::Ok, WireExecuted::Yes, "")),
        "{op}: a cancel of a call that finished answers the outcome the call ended with"
    );
    Ok(())
}

/// The problem document that says a call of an op that streams is not read.
fn the_problem_of_a_call_that_streams(call_id: &str) -> serde_json::Value {
    json!({
        "appError": null,
        "callId": call_id,
        "detail": "only a call of a request-response op can be attached to",
        "outcome": {
            "attempts": 0,
            "code": "REJECTED",
            "detailCode": "PATTERN_UNSUPPORTED",
            "executed": "NO",
            "rejectReason": "UNSUPPORTED"
        },
        "retryAfterMs": null,
        "status": 400,
        "title": "Rejected",
        "type": "urn:ostrel:outcome:REJECTED"
    })
}
