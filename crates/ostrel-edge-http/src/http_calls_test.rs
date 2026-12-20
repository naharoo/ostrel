use std::sync::Arc;

use axum::body::Body;
use axum::http::{Method, Response, StatusCode};
use ostrel_core::admission::AdmittedCall;
use ostrel_core::attachments::{CallRefused, CallWatch, Waiting};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    AppError, BranchResult, Executed, Final, Outcome, OutcomeCode,
};
use prost::Message as _;
use serde_json::json;

use crate::http_calls_support::{
    Log, MAX_SYNC_WAIT, answer_of, finished, polling, reading, reading_logged, rig, telling,
    unreadable, unused_calls,
};
use crate::test_support::{Node, admitted_call, calling_client, header, json_of};

const CREATE: &str = "/v1/ops/acme.orders.v1.Orders/Create";

fn node_admitting(admitted: AdmittedCall) -> Node {
    Node::default().programmed(Ok((calling_client(), admitted)))
}

async fn bytes_of(response: Response<Body>) -> Vec<u8> {
    axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("a body")
        .to_vec()
}

fn answered(finished: ostrel_core::attachments::Finished) -> Vec<Result<Waiting, CallRefused>> {
    vec![Ok(Waiting::Answered(finished))]
}

#[tokio::test]
async fn a_call_that_finishes_ok_is_answered_with_its_result_told_by_its_revision() {
    let admitted = admitted_call();
    let log = Log::default();
    let mut calls = unused_calls();
    calls.poll = polling(answered(finished(OutcomeCode::Ok, b"abc")), &log);
    let rig = rig(
        &node_admitting(admitted.clone()),
        calls,
        reading_logged(telling(false), &log),
    );

    let response = rig.call(Method::POST, CREATE, &[], b"{}").await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        header(&response, "ostrel-call-id"),
        Some(admitted.call_id.to_string())
    );
    assert_eq!(header(&response, "ostrel-outcome"), Some("OK".to_owned()));
    assert_eq!(header(&response, "ostrel-attempts"), Some("1".to_owned()));
    assert_eq!(
        header(&response, "content-type"),
        Some("application/json".to_owned())
    );
    assert_eq!(header(&response, "deprecation"), None);
    assert_eq!(header(&response, "preference-applied"), None);
    assert_eq!(
        log.entries(),
        vec![
            format!("poll {}", admitted.call_id),
            format!("telling op {} {}", admitted.op, admitted.revision),
        ]
    );
    assert_eq!(json_of(response).await, json!({"told": 3}));
}

#[tokio::test]
async fn an_op_deprecated_where_the_call_was_admitted_says_so_on_every_answer() {
    let mut admitted = admitted_call();
    admitted.deprecated = true;
    let log = Log::default();
    let mut calls = unused_calls();
    calls.poll = polling(answered(finished(OutcomeCode::ResponderLost, b"")), &log);
    let rig = rig(&node_admitting(admitted), calls, reading(telling(false)));

    let response = rig.call(Method::POST, CREATE, &[], b"{}").await;

    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    assert_eq!(header(&response, "deprecation"), Some("true".to_owned()));
}

#[tokio::test]
async fn a_protobuf_caller_is_answered_with_the_response_bytes_untold() {
    let log = Log::default();
    let mut calls = unused_calls();
    calls.poll = polling(answered(finished(OutcomeCode::Ok, b"\x0a\x03abc")), &log);
    let rig = rig(&node_admitting(admitted_call()), calls, unreadable());

    let response = rig
        .call(
            Method::POST,
            CREATE,
            &[("accept", "application/x-protobuf")],
            b"",
        )
        .await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        header(&response, "content-type"),
        Some("application/x-protobuf".to_owned())
    );
    assert_eq!(bytes_of(response).await, b"\x0a\x03abc".to_vec());
}

#[tokio::test]
async fn a_declared_error_is_a_problem_whose_payload_is_told_by_the_revision_of_the_call() {
    let mut ended = finished(OutcomeCode::AppError, b"");
    ended.outcome.app_error = Some(AppError {
        r#type: "acme.orders.v1.OutOfStock".to_owned(),
        payload: vec![1],
        retryable: false,
        message: "no stock".to_owned(),
    });
    let log = Log::default();
    let mut calls = unused_calls();
    calls.poll = polling(answered(ended), &log);
    let rig = rig(
        &node_admitting(admitted_call()),
        calls,
        reading(telling(false)),
    );

    let response = rig.call(Method::POST, CREATE, &[], b"{}").await;

    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        header(&response, "ostrel-outcome"),
        Some("APP_ERROR".to_owned())
    );
    let problem = json_of(response).await;
    assert_eq!(
        problem["appError"],
        json!({
            "type": "acme.orders.v1.OutOfStock",
            "message": "no stock",
            "retryable": false,
            "payload": {"error": "acme.orders.v1.OutOfStock"},
        })
    );
}

#[tokio::test]
async fn a_result_the_node_cannot_read_the_revision_of_is_internal_and_never_an_absent_result() {
    let log = Log::default();
    let mut calls = unused_calls();
    calls.poll = polling(answered(finished(OutcomeCode::Ok, b"abc")), &log);
    let rig = rig(&node_admitting(admitted_call()), calls, unreadable());

    let response = rig.call(Method::POST, CREATE, &[], b"{}").await;

    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        header(&response, "ostrel-outcome"),
        Some("INTERNAL".to_owned())
    );
    let problem = json_of(response).await;
    assert_eq!(problem["outcome"]["executed"], json!("YES"));
    assert_eq!(problem["outcome"]["attempts"], json!(1));
}

#[tokio::test]
async fn a_call_that_ended_with_nothing_to_tell_is_answered_with_its_own_status_though_its_revision_cannot_be_read()
 {
    for (form_header, body) in [(None, &b"{}"[..]), (Some("application/protobuf"), &b""[..])] {
        let log = Log::default();
        let mut calls = unused_calls();
        calls.poll = polling(answered(finished(OutcomeCode::ResponderLost, b"")), &log);
        let rig = rig(&node_admitting(admitted_call()), calls, unreadable());
        let headers: Vec<(&str, &str)> = form_header
            .into_iter()
            .flat_map(|value| [("content-type", value), ("accept", value)])
            .collect();

        let response = rig.call(Method::POST, CREATE, &headers, body).await;

        assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
        assert_eq!(
            header(&response, "ostrel-outcome"),
            Some("RESPONDER_LOST".to_owned())
        );
    }
}

#[test]
fn an_answer_that_needs_its_revision_and_has_none_is_refused_and_never_told_without_it() {
    let ok = finished(OutcomeCode::Ok, b"abc");

    for branches in [Vec::new(), vec![BranchResult::default()]] {
        let refused = super::told_response(
            &ok.outcome,
            &ok.response,
            &branches,
            crate::negotiation::ResponseForm::Json,
            None,
        );

        assert_eq!(
            refused.map(|_| ()),
            Err(crate::call_document::DocumentRefused::NoTelling)
        );
    }
}

#[tokio::test]
async fn a_result_that_cannot_be_told_is_internal_as_well() {
    let refusing = ostrel_core::call_revision::CallTelling::new(
        false,
        |_| Err(ostrel_core::call_revision::TellingRefused::UnknownErrorType("x".to_owned())),
        |_| unreachable!("no declared error"),
    );
    let log = Log::default();
    let mut calls = unused_calls();
    calls.poll = polling(answered(finished(OutcomeCode::Ok, b"abc")), &log);
    let rig = rig(&node_admitting(admitted_call()), calls, reading(refusing));

    let response = rig.call(Method::POST, CREATE, &[], b"{}").await;

    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        header(&response, "ostrel-outcome"),
        Some("INTERNAL".to_owned())
    );
}

/// What a test's logger wrote, one thread's worth.
#[derive(Clone, Default)]
struct Written(Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Written {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Written {
    fn text(&self) -> String {
        String::from_utf8_lossy(
            &self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
        .into_owned()
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Written {
    type Writer = Self;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_line_of_an_http_invoke_carries_the_context_of_its_call_and_its_span() {
    let written = Written::default();
    let _logger = tracing::subscriber::set_default(
        tracing_subscriber::fmt()
            .with_writer(written.clone())
            .with_ansi(false)
            .finish(),
    );
    let refusing = ostrel_core::call_revision::CallTelling::new(
        false,
        |_| Err(ostrel_core::call_revision::TellingRefused::UnknownErrorType("x".to_owned())),
        |_| unreachable!("no declared error"),
    );
    let log = Log::default();
    let mut calls = unused_calls();
    calls.poll = polling(answered(finished(OutcomeCode::Ok, b"abc")), &log);
    let mut admitted = admitted_call();
    admitted.log_trace = Some(ostrel_core::call_log::LogTrace {
        trace_id: ostrel_core::trace_context::TraceId::from_traceparent(
            "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01",
        )
        .expect("a trace id"),
        call_span: ostrel_core::responders::SpanId::from_nonzero(
            std::num::NonZeroU64::new(0xa1).expect("a span number"),
        ),
    });
    let call_id = admitted.call_id;
    let rig = rig(&node_admitting(admitted), calls, reading(refusing));

    rig.call(Method::POST, CREATE, &[], b"{}").await;

    let text = written.text();
    let line = text
        .lines()
        .find(|line| line.contains("the result of a call cannot be told"))
        .unwrap_or_else(|| panic!("the line is written: {text}"));
    for expected in [
        format!("call_id={call_id}"),
        "trace_id=0af7651916cd43dd8448eb211c80319c".to_owned(),
        "span_id=00000000000000a1".to_owned(),
        "op=acme.orders.v1.Orders/Create".to_owned(),
        "client_id=".to_owned(),
    ] {
        assert!(line.contains(&expected), "{expected} is not in {line}");
    }
}

#[tokio::test]
async fn respond_async_answers_202_at_once_naming_the_call_and_the_preference_applied() {
    let admitted = admitted_call();
    let rig = rig(
        &node_admitting(admitted.clone()),
        unused_calls(),
        unreadable(),
    );

    let response = rig
        .call(Method::POST, CREATE, &[("prefer", "respond-async")], b"{}")
        .await;

    assert_eq!(response.status(), StatusCode::ACCEPTED);
    assert_eq!(
        header(&response, "location"),
        Some(format!("/v1/calls/{}", admitted.call_id))
    );
    assert_eq!(
        header(&response, "ostrel-call-id"),
        Some(admitted.call_id.to_string())
    );
    assert_eq!(
        header(&response, "preference-applied"),
        Some("respond-async".to_owned())
    );
    assert_eq!(header(&response, "ostrel-outcome"), None);
    assert_eq!(header(&response, "ostrel-attempts"), None);
    assert_eq!(
        json_of(response).await,
        json!({"callId": admitted.call_id.to_string(), "state": "QUEUED"})
    );
}

#[tokio::test]
async fn respond_async_of_a_protobuf_caller_is_a_call_status_with_the_call_queued() {
    let admitted = admitted_call();
    let rig = rig(
        &node_admitting(admitted.clone()),
        unused_calls(),
        unreadable(),
    );

    let response = rig
        .call(
            Method::POST,
            CREATE,
            &[
                ("prefer", "respond-async"),
                ("accept", "application/x-protobuf"),
            ],
            b"",
        )
        .await;

    assert_eq!(response.status(), StatusCode::ACCEPTED);
    let status = ostrel_gateway_proto::ostrel::gateway::v1::CallStatus::decode(
        bytes_of(response).await.as_slice(),
    )
    .expect("a call status");
    assert_eq!(status.call_id, admitted.call_id.to_string());
    assert_eq!(
        status.state(),
        ostrel_gateway_proto::ostrel::gateway::v1::CallState::Queued
    );
}

#[tokio::test]
async fn a_call_still_running_when_the_sync_wait_ends_is_answered_202_with_its_location() {
    let admitted = admitted_call();
    let log = Log::default();
    let mut calls = unused_calls();
    calls.poll = polling(
        vec![Ok(Waiting::Poll {
            after: std::time::Duration::from_secs(1),
        })],
        &log,
    );
    let rig = rig(&node_admitting(admitted.clone()), calls, unreadable());
    let sent = rig.start(Method::POST, CREATE, &[], b"{}").await;

    rig.poll.asked(1).await;
    rig.hold.asked(1).await;
    rig.hold.end(0);
    let response = sent.await.expect("the request is answered");

    assert_eq!(rig.hold.durations(), vec![MAX_SYNC_WAIT]);
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    assert_eq!(
        header(&response, "location"),
        Some(format!("/v1/calls/{}", admitted.call_id))
    );
    assert_eq!(header(&response, "preference-applied"), None);
    assert_eq!(
        header(&response, "ostrel-call-id"),
        Some(admitted.call_id.to_string())
    );
    assert_eq!(header(&response, "ostrel-outcome"), None);
    assert_eq!(header(&response, "ostrel-attempts"), None);
    assert_eq!(
        json_of(response).await,
        json!({"callId": admitted.call_id.to_string()})
    );
}

#[tokio::test]
async fn the_watch_of_a_call_is_opened_before_its_first_read() {
    let log = Log::default();
    let mut calls = unused_calls();
    let watched = log.clone();
    calls.watch = Arc::new(move |call_id| {
        watched.add("watch");
        Box::pin(async move { CallWatch::unwatched(call_id) })
    });
    calls.poll = polling(answered(finished(OutcomeCode::Ok, b"")), &log);
    let admitted = admitted_call();
    let rig = rig(
        &node_admitting(admitted.clone()),
        calls,
        reading(telling(false)),
    );

    let response = rig.call(Method::POST, CREATE, &[], b"{}").await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        log.entries(),
        vec!["watch".to_owned(), format!("poll {}", admitted.call_id)]
    );
}

#[tokio::test]
async fn a_call_that_is_not_done_is_read_again_when_its_poll_comes_due_and_not_before() {
    let log = Log::default();
    let mut calls = unused_calls();
    calls.poll = polling(
        vec![
            Ok(Waiting::Poll {
                after: std::time::Duration::from_secs(1),
            }),
            Ok(Waiting::Answered(finished(OutcomeCode::Ok, b"ab"))),
        ],
        &log,
    );
    let rig = rig(
        &node_admitting(admitted_call()),
        calls,
        reading(telling(false)),
    );
    let sent = rig.start(Method::POST, CREATE, &[], b"{}").await;

    rig.poll.asked(1).await;
    assert_eq!(
        rig.poll.durations(),
        vec![std::time::Duration::from_secs(1)]
    );
    assert_eq!(log.entries().len(), 1);
    rig.poll.end(0);
    let response = sent.await.expect("the request is answered");

    assert_eq!(log.entries().len(), 2);
    assert_eq!(json_of(response).await, json!({"told": 2}));
}

#[tokio::test]
async fn a_call_that_changes_is_read_again_without_waiting_for_its_poll() {
    let admitted = admitted_call();
    let call_id = admitted.call_id;
    let (changed, told) = tokio::sync::oneshot::channel::<()>();
    let told = std::sync::Mutex::new(Some(told));
    let log = Log::default();
    let mut calls = unused_calls();
    calls.watch = Arc::new(move |watched| {
        let told = told.lock().unwrap().take().expect("one watch");
        let events: ostrel_core::attachments::EventStream =
            Box::pin(futures_util::stream::once(async move {
                drop(told.await);
                ostrel_core::attachments::BackendEvent::CallChanged {
                    call_id,
                    state: ostrel_core::attachments::BackendCallState::Completed,
                }
            }));
        Box::pin(async move { CallWatch::from_events(watched, events) })
    });
    calls.poll = polling(
        vec![
            Ok(Waiting::Poll {
                after: std::time::Duration::from_secs(3_600),
            }),
            Ok(Waiting::Answered(finished(OutcomeCode::Ok, b"a"))),
        ],
        &log,
    );
    let rig = rig(&node_admitting(admitted), calls, reading(telling(false)));
    let sent = rig.start(Method::POST, CREATE, &[], b"{}").await;

    rig.poll.asked(1).await;
    changed.send(()).expect("the watch is open");
    let response = sent.await.expect("the request is answered");

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        rig.poll.durations(),
        vec![std::time::Duration::from_secs(3_600)]
    );
}

#[tokio::test]
async fn a_call_the_poll_refuses_is_answered_as_the_refusal_says() {
    for (refusal, status, outcome) in [
        (
            CallRefused::NotFound {
                call_id: CallId::generate(),
            },
            StatusCode::NOT_FOUND,
            "REJECTED",
        ),
        (
            CallRefused::ResultExpired {
                call_id: CallId::generate(),
                code: OutcomeCode::Ok,
                executed: Executed::Yes,
                attempts: 1,
            },
            StatusCode::GONE,
            "RESULT_EXPIRED",
        ),
    ] {
        let log = Log::default();
        let mut calls = unused_calls();
        calls.poll = polling(vec![Err(refusal)], &log);
        let rig = rig(&node_admitting(admitted_call()), calls, unreadable());

        let response = rig.call(Method::POST, CREATE, &[], b"{}").await;

        assert_eq!(response.status(), status);
        assert_eq!(
            header(&response, "ostrel-outcome"),
            Some(outcome.to_owned())
        );
    }
}

#[tokio::test]
async fn a_broadcast_is_answered_with_its_outcome_and_the_result_of_each_branch() {
    let mut ended = finished(OutcomeCode::Ok, b"");
    ended.branches = vec![BranchResult {
        group: "eu".to_owned(),
        outcome: Some(Outcome {
            code: OutcomeCode::Ok.into(),
            executed: Executed::Yes.into(),
            attempts: 1,
            ..Outcome::default()
        }),
        payload: b"12".to_vec(),
    }];
    let log = Log::default();
    let mut calls = unused_calls();
    calls.poll = polling(answered(ended), &log);
    let rig = rig(
        &node_admitting(admitted_call()),
        calls,
        reading(telling(false)),
    );

    let response = rig.call(Method::POST, CREATE, &[], b"{}").await;

    assert_eq!(response.status(), StatusCode::OK);
    let document = json_of(response).await;
    assert_eq!(document["outcome"]["code"], json!("OK"));
    assert_eq!(
        document["branches"],
        json!([{
            "group": "eu",
            "outcome": {"code": "OK", "executed": "YES", "detailCode": "", "attempts": 1},
            "result": {"told": 2},
        }])
    );
}

#[tokio::test]
async fn a_broadcast_is_answered_to_a_protobuf_caller_as_the_gateway_final_message() {
    let mut ended = finished(OutcomeCode::Ok, b"");
    ended.branches = vec![BranchResult {
        group: "eu".to_owned(),
        outcome: Some(Outcome {
            code: OutcomeCode::Ok.into(),
            ..Outcome::default()
        }),
        payload: b"12".to_vec(),
    }];
    let admitted = admitted_call();
    let expected = Final {
        outcome: Some(Outcome {
            call_id: admitted.call_id.to_string(),
            ..ended.outcome.clone()
        }),
        payload: Vec::new(),
        branches: ended.branches.clone(),
    };
    let log = Log::default();
    let mut calls = unused_calls();
    calls.poll = polling(answered(ended), &log);
    let rig = rig(&node_admitting(admitted), calls, unreadable());

    let response = rig
        .call(
            Method::POST,
            CREATE,
            &[("accept", "application/x-protobuf")],
            b"",
        )
        .await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        Final::decode(bytes_of(response).await.as_slice()).expect("a final message"),
        expected
    );
}

#[tokio::test]
async fn a_broadcast_that_ended_incomplete_is_a_problem_listing_its_branches() {
    let mut ended = finished(OutcomeCode::Incomplete, b"");
    ended.branches = vec![BranchResult {
        group: "eu".to_owned(),
        outcome: Some(Outcome {
            code: OutcomeCode::Ok.into(),
            ..Outcome::default()
        }),
        payload: b"1".to_vec(),
    }];
    let log = Log::default();
    let mut calls = unused_calls();
    calls.poll = polling(answered(ended), &log);
    let rig = rig(
        &node_admitting(admitted_call()),
        calls,
        reading(telling(false)),
    );

    let response = rig.call(Method::POST, CREATE, &[], b"{}").await;

    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    let problem = json_of(response).await;
    assert_eq!(problem["branches"][0]["group"], json!("eu"));
    assert_eq!(problem["branches"][0]["result"], json!({"told": 1}));
}

#[tokio::test]
async fn the_poll_is_made_for_the_attachment_of_the_call_the_caller_was_admitted_for() {
    let admitted = admitted_call();
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut calls = unused_calls();
    let recorded = Arc::clone(&seen);
    calls.poll = Arc::new(move |attachment| {
        recorded.lock().unwrap().push(attachment);
        Box::pin(async { Ok(Waiting::Answered(finished(OutcomeCode::Ok, b""))) })
    });
    let rig = rig(
        &node_admitting(admitted.clone()),
        calls,
        reading(telling(false)),
    );

    drop(rig.call(Method::POST, CREATE, &[], b"{}").await);

    assert_eq!(
        *seen.lock().unwrap(),
        vec![ostrel_core::attachments::Attachment::of_caller(&admitted)]
    );
}

#[tokio::test]
async fn a_call_that_ended_as_the_wait_ran_out_is_answered_with_its_result_and_not_202() {
    let admitted = admitted_call();
    let log = Log::default();
    let mut calls = unused_calls();
    calls.poll = polling(
        vec![
            Ok(Waiting::Poll {
                after: std::time::Duration::from_secs(1),
            }),
            Ok(Waiting::Answered(finished(OutcomeCode::Ok, b"abc"))),
        ],
        &log,
    );
    let rig = rig(
        &node_admitting(admitted.clone()),
        calls,
        reading(telling(false)),
    );
    let sent = rig.start(Method::POST, CREATE, &[], b"{}").await;

    rig.poll.asked(1).await;
    rig.hold.asked(1).await;
    rig.hold.end(0);
    let response = sent.await.expect("the request is answered");

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(header(&response, "ostrel-outcome"), Some("OK".to_owned()));
    assert_eq!(json_of(response).await, json!({"told": 3}));
    assert_eq!(
        log.entries(),
        vec![
            format!("poll {}", admitted.call_id),
            format!("poll {}", admitted.call_id),
        ]
    );
}

#[tokio::test]
async fn a_call_the_poll_refuses_as_the_wait_ran_out_is_answered_as_the_refusal_says() {
    let admitted = admitted_call();
    let mut calls = unused_calls();
    calls.poll = polling(
        vec![
            Ok(Waiting::Poll {
                after: std::time::Duration::from_secs(1),
            }),
            Err(CallRefused::NotFound {
                call_id: admitted.call_id,
            }),
        ],
        &Log::default(),
    );
    let rig = rig(&node_admitting(admitted), calls, unreadable());
    let sent = rig.start(Method::POST, CREATE, &[], b"{}").await;

    rig.poll.asked(1).await;
    rig.hold.asked(1).await;
    rig.hold.end(0);
    let response = sent.await.expect("the request is answered");

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        header(&response, "ostrel-outcome"),
        Some("REJECTED".to_owned())
    );
}

#[tokio::test]
async fn a_drain_that_starts_while_a_request_waits_answers_202_with_its_location_and_cancels_nothing()
 {
    let admitted = admitted_call();
    let log = Log::default();
    let mut calls = unused_calls();
    calls.poll = polling(
        vec![Ok(Waiting::Poll {
            after: std::time::Duration::from_secs(1),
        })],
        &log,
    );
    let rig = rig(&node_admitting(admitted.clone()), calls, unreadable());
    let sent = rig.start(Method::POST, CREATE, &[], b"{}").await;

    rig.poll.asked(1).await;
    rig.hold.asked(1).await;
    rig.drain.start();
    let response = answer_of(sent).await;

    assert_eq!(response.status(), StatusCode::ACCEPTED);
    assert_eq!(
        header(&response, "location"),
        Some(format!("/v1/calls/{}", admitted.call_id))
    );
    assert_eq!(
        header(&response, "ostrel-call-id"),
        Some(admitted.call_id.to_string())
    );
    assert_eq!(
        json_of(response).await,
        json!({"callId": admitted.call_id.to_string()})
    );
    assert_eq!(
        log.entries(),
        vec![
            format!("poll {}", admitted.call_id),
            format!("poll {}", admitted.call_id),
        ],
        "the call is read once more as the drain ends the wait, and nothing is cancelled"
    );
}

#[tokio::test]
async fn a_call_that_ended_as_the_drain_started_is_answered_with_its_result_and_not_202() {
    let admitted = admitted_call();
    let log = Log::default();
    let mut calls = unused_calls();
    calls.poll = polling(
        vec![
            Ok(Waiting::Poll {
                after: std::time::Duration::from_secs(1),
            }),
            Ok(Waiting::Answered(finished(OutcomeCode::Ok, b"abc"))),
        ],
        &log,
    );
    let rig = rig(
        &node_admitting(admitted.clone()),
        calls,
        reading(telling(false)),
    );
    let sent = rig.start(Method::POST, CREATE, &[], b"{}").await;

    rig.poll.asked(1).await;
    rig.hold.asked(1).await;
    rig.drain.start();
    let response = answer_of(sent).await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_of(response).await, json!({"told": 3}));
}

#[tokio::test]
async fn a_call_the_poll_refuses_as_the_drain_starts_is_answered_as_the_refusal_says() {
    let admitted = admitted_call();
    let mut calls = unused_calls();
    calls.poll = polling(
        vec![
            Ok(Waiting::Poll {
                after: std::time::Duration::from_secs(1),
            }),
            Err(CallRefused::NotFound {
                call_id: admitted.call_id,
            }),
        ],
        &Log::default(),
    );
    let rig = rig(&node_admitting(admitted), calls, unreadable());
    let sent = rig.start(Method::POST, CREATE, &[], b"{}").await;

    rig.poll.asked(1).await;
    rig.hold.asked(1).await;
    rig.drain.start();
    let response = answer_of(sent).await;

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

fn the_trace_of_a_call() -> ostrel_core::call_log::LogTrace {
    ostrel_core::call_log::LogTrace {
        trace_id: ostrel_core::trace_context::TraceId::from_traceparent(
            "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01",
        )
        .expect("a trace id"),
        call_span: ostrel_core::responders::SpanId::from_nonzero(
            std::num::NonZeroU64::new(0xa1).expect("a span number"),
        ),
    }
}

async fn a_line_of_the_events_of_a_call(trace: Option<ostrel_core::call_log::LogTrace>) -> String {
    let written = Written::default();
    let _logger = tracing::subscriber::set_default(
        tracing_subscriber::fmt()
            .with_writer(written.clone())
            .with_ansi(false)
            .finish(),
    );
    let call_id = CallId::generate();
    let mut calls = unused_calls();
    calls.attach = crate::http_calls_support::attaching_in(
        trace,
        vec![Ok(ostrel_core::attachments::Attached::Finished(finished(
            OutcomeCode::Ok,
            b"abc",
        )))],
        &Log::default(),
    );
    let rig = rig(&Node::default(), calls, unreadable());

    let response = rig
        .call(
            Method::GET,
            &format!("/v1/calls/{call_id}/events"),
            &[],
            b"",
        )
        .await;
    axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("the events end");

    let text = written.text();
    text.lines()
        .find(|line| line.contains("the result of a call cannot be told"))
        .unwrap_or_else(|| panic!("the line is written: {text}"))
        .to_owned()
}

#[tokio::test(flavor = "current_thread")]
async fn a_line_of_a_re_attach_over_http_carries_the_trace_and_span_of_the_call_it_read() {
    let line = a_line_of_the_events_of_a_call(Some(the_trace_of_a_call())).await;

    for expected in [
        "trace_id=0af7651916cd43dd8448eb211c80319c",
        "span_id=00000000000000a1",
    ] {
        assert!(line.contains(expected), "{expected} is not in {line}");
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_line_of_a_re_attach_over_http_to_a_call_with_no_trace_carries_neither_id() {
    let line = a_line_of_the_events_of_a_call(None).await;

    assert!(!line.contains("trace_id"), "{line}");
    assert!(!line.contains("span_id"), "{line}");
}
