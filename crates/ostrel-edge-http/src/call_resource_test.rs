use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Method, Response, StatusCode};
use ostrel_core::attachments::{
    BackendCallState, BackendEvent, CallLookup, CallRefused, CallState, CallWatch, CancelAnswer,
    EventStream, Standing,
};
use ostrel_core::cancellation::{CallMove, CancelResult, KeyCancelRefused, LedTo, Made, Moved};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    AppError, BranchResult, CallState as WireState, CallStatus, Executed, Outcome, OutcomeCode,
};
use prost::Message as _;
use serde_json::json;

use crate::http_calls_support::{
    FAILURE_BOUND, Log, POLL_INTERVAL, answer_of, finished, looking_up, looking_up_after_cancel,
    lookup_of, reading, reading_logged, rig, running, telling, unreadable, unused_calls,
};
use crate::test_support::{CLIENT, Node, header, json_of};

const OP: &str = "acme.orders.v1.Orders/Create";

fn call_path(call_id: CallId) -> String {
    format!("/v1/calls/{call_id}")
}

async fn bytes_of(response: Response<Body>) -> Vec<u8> {
    axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("a body")
        .to_vec()
}

fn moved() -> Moved {
    Moved {
        made: Made::New,
        call: CallMove {
            sampled: false,
            trace_id: None,
            op: OP.parse().expect("an op id"),
            exchange_pattern:
                ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern::RequestResponse,
            admitted_at: ostrel_gateway_proto::identifiers::Ts::try_from(1_800_000_000_000_000)
                .expect("an instant"),
            left: BackendCallState::Running,
            entered: BackendCallState::Running,
            outcome: None,
            led_to: LedTo::Nothing,
        },
        attempts: Vec::new(),
    }
}

fn the_node() -> Node {
    Node::default()
}

#[tokio::test]
async fn a_completed_call_is_told_with_its_result_in_the_revision_of_its_record() {
    let call_id = CallId::generate();
    let log = Log::default();
    let mut calls = unused_calls();
    calls.look_up = looking_up(vec![Ok(lookup_of(finished(OutcomeCode::Ok, b"abc")))], &log);
    let rig = rig(&the_node(), calls, reading_logged(telling(false), &log));

    let response = rig.call(Method::GET, &call_path(call_id), &[], b"").await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        header(&response, "ostrel-call-id"),
        Some(call_id.to_string())
    );
    assert_eq!(header(&response, "ostrel-outcome"), Some("OK".to_owned()));
    assert_eq!(header(&response, "ostrel-attempts"), Some("1".to_owned()));
    assert_eq!(header(&response, "deprecation"), None);
    assert_eq!(header(&response, "preference-applied"), None);
    let document = json_of(response).await;
    assert_eq!(document["state"], json!("COMPLETED"));
    assert_eq!(document["result"], json!({"told": 3}));
    assert_eq!(document.get("payload"), None);
    assert_eq!(
        log.entries(),
        vec![
            format!("look up {CLIENT} {call_id} public"),
            format!("telling call {call_id}"),
        ]
    );
}

#[tokio::test]
async fn a_call_that_ended_badly_is_still_a_200_and_says_so_in_its_body_and_in_the_outcome_header()
{
    let call_id = CallId::generate();
    let log = Log::default();
    let mut calls = unused_calls();
    calls.look_up = looking_up(
        vec![Ok(lookup_of(finished(OutcomeCode::ResponderLost, b"")))],
        &log,
    );
    let rig = rig(&the_node(), calls, reading(telling(false)));

    let response = rig.call(Method::GET, &call_path(call_id), &[], b"").await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        header(&response, "ostrel-outcome"),
        Some("RESPONDER_LOST".to_owned())
    );
    let document = json_of(response).await;
    assert_eq!(document["outcome"]["code"], json!("RESPONDER_LOST"));
    assert_eq!(document.get("result"), None);
}

#[tokio::test]
async fn a_declared_error_is_told_in_the_outcome_of_the_status() {
    let mut ended = finished(OutcomeCode::AppError, b"");
    ended.outcome.app_error = Some(AppError {
        r#type: "acme.orders.v1.OutOfStock".to_owned(),
        payload: vec![1],
        retryable: false,
        message: "no stock".to_owned(),
    });
    let log = Log::default();
    let mut calls = unused_calls();
    calls.look_up = looking_up(vec![Ok(lookup_of(ended))], &log);
    let rig = rig(&the_node(), calls, reading(telling(false)));

    let response = rig
        .call(Method::GET, &call_path(CallId::generate()), &[], b"")
        .await;

    assert_eq!(response.status(), StatusCode::OK);
    let document = json_of(response).await;
    assert_eq!(
        document["outcome"]["appError"]["payload"],
        json!({"error": "acme.orders.v1.OutOfStock"})
    );
}

#[tokio::test]
async fn a_call_that_goes_on_is_told_by_its_state_and_has_no_outcome_header() {
    let log = Log::default();
    let mut calls = unused_calls();
    calls.look_up = looking_up(vec![Ok(running(CallState::Running))], &log);
    let rig = rig(&the_node(), calls, reading(telling(false)));

    let response = rig
        .call(Method::GET, &call_path(CallId::generate()), &[], b"")
        .await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(header(&response, "ostrel-outcome"), None);
    let document = json_of(response).await;
    assert_eq!(document["state"], json!("RUNNING"));
    assert_eq!(document.get("outcome"), None);
}

#[tokio::test]
async fn an_op_deprecated_in_the_revision_of_the_call_is_told_on_the_status() {
    for lookup in [
        running(CallState::Queued),
        lookup_of(finished(OutcomeCode::Ok, b"")),
    ] {
        let log = Log::default();
        let mut calls = unused_calls();
        calls.look_up = looking_up(vec![Ok(lookup)], &log);
        let rig = rig(&the_node(), calls, reading(telling(true)));

        let response = rig
            .call(Method::GET, &call_path(CallId::generate()), &[], b"")
            .await;

        assert_eq!(header(&response, "deprecation"), Some("true".to_owned()));
    }
}

#[tokio::test]
async fn a_call_the_party_may_not_have_is_404_and_so_is_an_id_that_is_no_call_id() {
    let call_id = CallId::generate();
    let log = Log::default();
    let mut calls = unused_calls();
    calls.look_up = looking_up(vec![Err(CallRefused::NotFound { call_id })], &log);
    let rig = rig(&the_node(), calls, unreadable());

    let unknown = rig.call(Method::GET, &call_path(call_id), &[], b"").await;
    let malformed = rig
        .call(Method::GET, "/v1/calls/not-a-call", &[], b"")
        .await;

    for response in [unknown, malformed] {
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        assert_eq!(
            header(&response, "ostrel-outcome"),
            Some("REJECTED".to_owned())
        );
        assert_eq!(json_of(response).await["detail"], json!("unknown call"));
    }
    assert_eq!(log.entries().len(), 1);
}

#[tokio::test]
async fn a_call_whose_result_expired_is_a_200_whose_outcome_is_result_expired() {
    let call_id = CallId::generate();
    let log = Log::default();
    let mut calls = unused_calls();
    calls.look_up = looking_up(
        vec![Err(CallRefused::ResultExpired {
            call_id,
            code: OutcomeCode::Ok,
            executed: Executed::Yes,
            attempts: 2,
        })],
        &log,
    );
    let rig = rig(&the_node(), calls, unreadable());

    let response = rig.call(Method::GET, &call_path(call_id), &[], b"").await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        header(&response, "ostrel-outcome"),
        Some("RESULT_EXPIRED".to_owned())
    );
    let document = json_of(response).await;
    assert_eq!(document["state"], json!("COMPLETED"));
    assert_eq!(document["outcome"]["code"], json!("RESULT_EXPIRED"));
}

#[tokio::test]
async fn a_call_the_node_cannot_read_is_internal() {
    let call_id = CallId::generate();
    let log = Log::default();
    let mut calls = unused_calls();
    calls.look_up = looking_up(vec![Err(CallRefused::NoFinalOutcome { call_id })], &log);
    let rig = rig(&the_node(), calls, unreadable());

    let response = rig.call(Method::GET, &call_path(call_id), &[], b"").await;

    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        header(&response, "ostrel-outcome"),
        Some("INTERNAL".to_owned())
    );
}

#[tokio::test]
async fn a_result_the_revision_of_its_call_cannot_tell_is_internal_and_never_a_status_without_its_result()
 {
    let mut calls = unused_calls();
    calls.look_up = looking_up(
        vec![Ok(lookup_of(finished(OutcomeCode::Ok, b"abc")))],
        &Log::default(),
    );
    let rig = rig(&the_node(), calls, unreadable());

    let response = rig
        .call(Method::GET, &call_path(CallId::generate()), &[], b"")
        .await;

    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        header(&response, "ostrel-outcome"),
        Some("INTERNAL".to_owned())
    );
}

#[tokio::test]
async fn a_status_the_node_cannot_tell_says_what_the_other_answers_of_an_untold_result_say() {
    let call_id = CallId::generate();
    let mut calls = unused_calls();
    calls.look_up = looking_up(
        vec![Ok(lookup_of(finished(OutcomeCode::Ok, b"abc")))],
        &Log::default(),
    );
    let rig = rig(&the_node(), calls, unreadable());

    let response = rig.call(Method::GET, &call_path(call_id), &[], b"").await;

    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let problem = json_of(response).await;
    assert_eq!(
        problem["detail"],
        json!("the result of the call cannot be told")
    );
    assert_eq!(problem["callId"], json!(call_id.to_string()));
}

#[tokio::test]
async fn a_protobuf_caller_is_given_the_call_status_with_its_payload_untold() {
    let call_id = CallId::generate();
    let log = Log::default();
    let mut calls = unused_calls();
    calls.look_up = looking_up(
        vec![Ok(lookup_of(finished(OutcomeCode::Ok, b"\x0a\x03abc")))],
        &log,
    );
    let rig = rig(&the_node(), calls, reading(telling(true)));

    let response = rig
        .call(
            Method::GET,
            &call_path(call_id),
            &[("accept", "application/x-protobuf")],
            b"",
        )
        .await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        header(&response, "content-type"),
        Some("application/x-protobuf".to_owned())
    );
    assert_eq!(header(&response, "ostrel-outcome"), Some("OK".to_owned()));
    assert_eq!(header(&response, "deprecation"), Some("true".to_owned()));
    let status = CallStatus::decode(bytes_of(response).await.as_slice()).expect("a call status");
    assert_eq!(status.call_id, call_id.to_string());
    assert_eq!(status.state(), WireState::Completed);
    assert_eq!(status.payload, b"\x0a\x03abc".to_vec());
}

#[tokio::test]
async fn a_status_cannot_be_read_as_an_event_stream() {
    let rig = rig(&the_node(), unused_calls(), unreadable());

    let response = rig
        .call(
            Method::GET,
            &call_path(CallId::generate()),
            &[("accept", "text/event-stream")],
            b"",
        )
        .await;

    assert_eq!(response.status(), StatusCode::NOT_ACCEPTABLE);
}

#[tokio::test]
async fn a_wait_ends_with_the_call_when_its_state_changes_and_says_what_wait_it_applied() {
    let call_id = CallId::generate();
    let log = Log::default();
    let mut calls = unused_calls();
    calls.look_up = looking_up(
        vec![
            Ok(running(CallState::Running)),
            Ok(lookup_of(finished(OutcomeCode::Ok, b"ab"))),
        ],
        &log,
    );
    let rig = rig(&the_node(), calls, reading(telling(false)));
    let sent = rig
        .start(
            Method::GET,
            &call_path(call_id),
            &[("prefer", "wait=30")],
            b"",
        )
        .await;

    rig.hold.asked(1).await;
    rig.poll.asked(1).await;
    assert_eq!(log.entries().len(), 1);
    assert_eq!(rig.hold.durations(), vec![Duration::from_secs(30)]);
    assert_eq!(rig.poll.durations(), vec![POLL_INTERVAL]);
    rig.poll.end(0);
    let response = sent.await.expect("the request is answered");

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        header(&response, "preference-applied"),
        Some("wait=30".to_owned())
    );
    assert_eq!(json_of(response).await["result"], json!({"told": 2}));
    assert_eq!(log.entries().len(), 2);
}

#[tokio::test]
async fn a_wait_longer_than_a_minute_is_applied_as_a_minute_and_says_so() {
    let log = Log::default();
    let mut calls = unused_calls();
    calls.look_up = looking_up(vec![Ok(running(CallState::Running))], &log);
    let rig = rig(&the_node(), calls, reading(telling(false)));
    let sent = rig
        .start(
            Method::GET,
            &call_path(CallId::generate()),
            &[("prefer", "wait=600")],
            b"",
        )
        .await;

    rig.hold.asked(1).await;
    rig.hold.end(0);
    let response = sent.await.expect("the request is answered");

    assert_eq!(rig.hold.durations(), vec![Duration::from_secs(60)]);
    assert_eq!(
        header(&response, "preference-applied"),
        Some("wait=60".to_owned())
    );
}

#[tokio::test]
async fn a_wait_that_runs_out_answers_with_the_call_as_it_was_last_read() {
    let log = Log::default();
    let mut calls = unused_calls();
    calls.look_up = looking_up(vec![Ok(running(CallState::Queued))], &log);
    let rig = rig(&the_node(), calls, reading(telling(false)));
    let sent = rig
        .start(
            Method::GET,
            &call_path(CallId::generate()),
            &[("prefer", "wait=5")],
            b"",
        )
        .await;

    rig.poll.asked(1).await;
    rig.hold.end(0);
    let response = sent.await.expect("the request is answered");

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_of(response).await["state"], json!("QUEUED"));
    assert_eq!(log.entries().len(), 1);
}

#[tokio::test]
async fn a_change_that_is_not_of_the_state_does_not_end_the_wait() {
    let mut progressed = running(CallState::Running);
    if let CallLookup::InProgress { progress, .. } = &mut progressed {
        progress.progress = Some(ostrel_gateway_proto::ostrel::gateway::v1::Progress {
            percent: Some(50),
            ..ostrel_gateway_proto::ostrel::gateway::v1::Progress::default()
        });
    }
    let log = Log::default();
    let mut calls = unused_calls();
    calls.look_up = looking_up(
        vec![
            Ok(running(CallState::Running)),
            Ok(progressed),
            Ok(running(CallState::Backoff)),
        ],
        &log,
    );
    let rig = rig(&the_node(), calls, reading(telling(false)));
    let sent = rig
        .start(
            Method::GET,
            &call_path(CallId::generate()),
            &[("prefer", "wait=30")],
            b"",
        )
        .await;

    rig.poll.asked(1).await;
    rig.poll.end(0);
    rig.poll.asked(2).await;
    assert_eq!(log.entries().len(), 2);
    assert!(!sent.is_finished());
    rig.poll.end(1);
    let response = sent.await.expect("the request is answered");

    assert_eq!(log.entries().len(), 3);
    assert_eq!(json_of(response).await["state"], json!("BACKOFF"));
}

#[tokio::test]
async fn a_cancel_requested_while_waiting_ends_the_wait() {
    let mut cancelled = running(CallState::Running);
    if let CallLookup::InProgress { progress, .. } = &mut cancelled {
        progress.cancel_requested = true;
    }
    let log = Log::default();
    let mut calls = unused_calls();
    calls.look_up = looking_up(vec![Ok(running(CallState::Running)), Ok(cancelled)], &log);
    let rig = rig(&the_node(), calls, reading(telling(false)));
    let sent = rig
        .start(
            Method::GET,
            &call_path(CallId::generate()),
            &[("prefer", "wait=30")],
            b"",
        )
        .await;

    rig.poll.asked(1).await;
    rig.poll.end(0);
    let response = sent.await.expect("the request is answered");

    assert_eq!(json_of(response).await["cancelRequested"], json!(true));
}

#[tokio::test]
async fn a_call_that_is_done_is_answered_at_once_whatever_the_wait() {
    let log = Log::default();
    let mut calls = unused_calls();
    calls.look_up = looking_up(vec![Ok(lookup_of(finished(OutcomeCode::Ok, b"")))], &log);
    let rig = rig(&the_node(), calls, reading(telling(false)));

    let response = rig
        .call(
            Method::GET,
            &call_path(CallId::generate()),
            &[("prefer", "wait=30")],
            b"",
        )
        .await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        header(&response, "preference-applied"),
        Some("wait=30".to_owned())
    );
    assert_eq!(rig.hold.durations(), Vec::<Duration>::new());
    assert_eq!(rig.poll.durations(), Vec::<Duration>::new());
}

#[tokio::test]
async fn a_wait_of_zero_reads_once_and_asks_for_no_wait() {
    let log = Log::default();
    let mut calls = unused_calls();
    calls.look_up = looking_up(vec![Ok(running(CallState::Running))], &log);
    let rig = rig(&the_node(), calls, reading(telling(false)));

    let response = rig
        .call(
            Method::GET,
            &call_path(CallId::generate()),
            &[("prefer", "wait=0")],
            b"",
        )
        .await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(rig.hold.durations(), Vec::<Duration>::new());
    assert_eq!(log.entries().len(), 1);
}

#[tokio::test]
async fn a_read_with_no_wait_preferred_reads_once_and_applies_no_preference() {
    let log = Log::default();
    let mut calls = unused_calls();
    calls.look_up = looking_up(vec![Ok(running(CallState::Running))], &log);
    let rig = rig(&the_node(), calls, reading(telling(false)));

    let response = rig
        .call(Method::GET, &call_path(CallId::generate()), &[], b"")
        .await;

    assert_eq!(header(&response, "preference-applied"), None);
    assert_eq!(rig.hold.durations(), Vec::<Duration>::new());
    assert_eq!(log.entries().len(), 1);
}

#[tokio::test]
async fn a_change_the_watch_announces_is_read_without_waiting_for_the_poll() {
    let call_id = CallId::generate();
    let (changed, told) = tokio::sync::oneshot::channel::<()>();
    let told = std::sync::Mutex::new(Some(told));
    let log = Log::default();
    let mut calls = unused_calls();
    calls.watch = Arc::new(move |watched| {
        let told = told.lock().unwrap().take().expect("one watch");
        let events: EventStream = Box::pin(futures_util::stream::once(async move {
            drop(told.await);
            BackendEvent::CallChanged {
                call_id: watched,
                state: BackendCallState::Completed,
            }
        }));
        Box::pin(async move { CallWatch::from_events(watched, events) })
    });
    calls.look_up = looking_up(
        vec![
            Ok(running(CallState::Running)),
            Ok(lookup_of(finished(OutcomeCode::Ok, b""))),
        ],
        &log,
    );
    let rig = rig(&the_node(), calls, reading(telling(false)));
    let sent = rig
        .start(
            Method::GET,
            &call_path(call_id),
            &[("prefer", "wait=30")],
            b"",
        )
        .await;

    rig.poll.asked(1).await;
    changed.send(()).expect("the watch is open");
    let response = sent.await.expect("the request is answered");

    assert_eq!(json_of(response).await["state"], json!("COMPLETED"));
    assert_eq!(rig.poll.durations(), vec![POLL_INTERVAL]);
}

#[tokio::test]
async fn a_call_that_turns_unknown_while_waited_on_is_404() {
    let call_id = CallId::generate();
    let log = Log::default();
    let mut calls = unused_calls();
    calls.look_up = looking_up(
        vec![
            Ok(running(CallState::Running)),
            Err(CallRefused::NotFound { call_id }),
        ],
        &log,
    );
    let rig = rig(&the_node(), calls, reading(telling(false)));
    let sent = rig
        .start(
            Method::GET,
            &call_path(call_id),
            &[("prefer", "wait=30")],
            b"",
        )
        .await;

    rig.poll.asked(1).await;
    rig.poll.end(0);
    let response = sent.await.expect("the request is answered");

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

fn standing_answer(state: CallState) -> CancelAnswer {
    CancelAnswer::Status(running(state))
}

#[tokio::test]
async fn a_cancel_by_id_asks_the_node_to_stop_the_call_and_answers_where_it_stands() {
    let call_id = CallId::generate();
    let log = Log::default();
    let asked = log.clone();
    let mut calls = unused_calls();
    calls.cancel_on = Arc::new(move |party, id, reason, listener| {
        asked.add(&format!(
            "cancel {} {id} {} {}",
            party.client.id,
            reason.as_str(),
            listener.name
        ));
        Box::pin(async move {
            Ok(CancelResult::Stopping {
                call_id: id,
                moved: moved(),
            })
        })
    });
    calls.look_up_after_cancel =
        looking_up_after_cancel(vec![Ok(standing_answer(CallState::Running))], &log);
    let rig = rig(&the_node(), calls, reading(telling(false)));

    let response = rig
        .call(
            Method::POST,
            &format!("/v1/calls/{call_id}:cancel"),
            &[],
            br#"{"reason":"changed my mind"}"#,
        )
        .await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        log.entries(),
        vec![
            format!("cancel {CLIENT} {call_id} changed my mind public"),
            format!("look up after cancel {CLIENT} {call_id} public"),
        ]
    );
    assert_eq!(json_of(response).await["state"], json!("RUNNING"));
}

#[tokio::test]
async fn a_cancel_of_a_call_that_finished_answers_with_its_outcome() {
    let call_id = CallId::generate();
    let log = Log::default();
    let mut calls = unused_calls();
    calls.cancel_on = Arc::new(|_, id, _, _| {
        Box::pin(async move {
            Ok(CancelResult::Finished {
                call_id: id,
                outcome: finished(OutcomeCode::Ok, b"").outcome,
                moved: moved(),
            })
        })
    });
    calls.look_up_after_cancel = looking_up_after_cancel(
        vec![Ok(CancelAnswer::Status(lookup_of(finished(
            OutcomeCode::Ok,
            b"x",
        ))))],
        &log,
    );
    let rig = rig(&the_node(), calls, reading(telling(false)));

    let response = rig
        .call(
            Method::POST,
            &format!("/v1/calls/{call_id}:cancel"),
            &[],
            b"",
        )
        .await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(header(&response, "ostrel-outcome"), Some("OK".to_owned()));
    assert_eq!(json_of(response).await["result"], json!({"told": 1}));
}

#[tokio::test]
async fn a_party_that_may_cancel_but_not_attach_is_told_the_standing_of_the_call_alone() {
    let call_id = CallId::generate();
    let log = Log::default();
    let mut calls = unused_calls();
    calls.cancel_on = Arc::new(|_, id, _, _| {
        Box::pin(async move {
            Ok(CancelResult::Stopping {
                call_id: id,
                moved: moved(),
            })
        })
    });
    calls.look_up_after_cancel = looking_up_after_cancel(
        vec![Ok(CancelAnswer::Standing(Standing {
            state: CallState::Completed,
            cancel_requested: true,
            ended: Some(OutcomeCode::Cancelled),
        }))],
        &log,
    );
    let rig = rig(&the_node(), calls, unreadable());

    let response = rig
        .call(
            Method::POST,
            &format!("/v1/calls/{call_id}:cancel"),
            &[],
            b"{}",
        )
        .await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        header(&response, "ostrel-outcome"),
        Some("CANCELLED".to_owned())
    );
    let document = json_of(response).await;
    assert_eq!(document["state"], json!("COMPLETED"));
    assert_eq!(document["cancelRequested"], json!(true));
    assert_eq!(document.get("op"), None);
    assert_eq!(document.get("result"), None);
}

#[tokio::test]
async fn a_cancel_of_a_call_that_is_not_there_or_not_the_party_s_is_404_and_looks_nothing_up() {
    let call_id = CallId::generate();
    let mut calls = unused_calls();
    calls.cancel_on = Arc::new(|_, _, _, _| Box::pin(async { Ok(CancelResult::NotFound) }));
    let rig = rig(&the_node(), calls, unreadable());

    let response = rig
        .call(
            Method::POST,
            &format!("/v1/calls/{call_id}:cancel"),
            &[],
            b"{}",
        )
        .await;

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(json_of(response).await["detail"], json!("unknown call"));
}

#[tokio::test]
async fn a_cancel_the_node_refuses_is_answered_as_the_refusal_says() {
    let call_id = CallId::generate();
    let mut calls = unused_calls();
    calls.cancel_on =
        Arc::new(move |_, _, _, _| Box::pin(async move { Err(CallRefused::NotFound { call_id }) }));
    let rig = rig(&the_node(), calls, unreadable());

    let response = rig
        .call(
            Method::POST,
            &format!("/v1/calls/{call_id}:cancel"),
            &[],
            b"{}",
        )
        .await;

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_cancel_that_names_no_call_or_a_reason_that_is_not_one_asks_the_node_nothing() {
    let rig = rig(
        &the_node().with_body_limit(2_048),
        unused_calls(),
        unreadable(),
    );
    let call_id = CallId::generate();
    let too_long = format!(r#"{{"reason":"{}"}}"#, "r".repeat(257));

    let cases = [
        (
            "/v1/calls/not-a-call:cancel".to_owned(),
            b"{}".to_vec(),
            StatusCode::NOT_FOUND,
        ),
        (
            format!("/v1/calls/{call_id}:cancel"),
            b"{not json".to_vec(),
            StatusCode::BAD_REQUEST,
        ),
        (
            format!("/v1/calls/{call_id}:cancel"),
            b"[]".to_vec(),
            StatusCode::BAD_REQUEST,
        ),
        (
            format!("/v1/calls/{call_id}:cancel"),
            br#"{"reason":7}"#.to_vec(),
            StatusCode::BAD_REQUEST,
        ),
        (
            format!("/v1/calls/{call_id}:cancel"),
            br#"{"reasons":"x"}"#.to_vec(),
            StatusCode::BAD_REQUEST,
        ),
        (
            format!("/v1/calls/{call_id}:cancel"),
            too_long.into_bytes(),
            StatusCode::BAD_REQUEST,
        ),
    ];
    for (path, body, status) in cases {
        let response = rig.call(Method::POST, &path, &[], &body).await;

        assert_eq!(
            response.status(),
            status,
            "{path} {}",
            String::from_utf8_lossy(&body)
        );
    }
}

#[tokio::test]
async fn a_cancel_by_key_names_the_call_by_the_key_of_the_party_s_own_scope() {
    let call_id = CallId::generate();
    let log = Log::default();
    let asked = log.clone();
    let mut calls = unused_calls();
    calls.cancel_by_key = Arc::new(move |party, op, key, reason, listener| {
        asked.add(&format!(
            "cancel by key {} {op} {key} {} {}",
            party.client.id,
            reason.as_str(),
            listener.name
        ));
        Box::pin(async move {
            Ok(CancelResult::Stopping {
                call_id,
                moved: moved(),
            })
        })
    });
    calls.look_up_after_cancel =
        looking_up_after_cancel(vec![Ok(standing_answer(CallState::Running))], &log);
    let rig = rig(&the_node(), calls, reading(telling(false)));

    let response = rig
        .call(
            Method::POST,
            &format!("/v1/ops/{OP}:cancel"),
            &[],
            br#"{"idempotencyKey":"k-1","reason":"r"}"#,
        )
        .await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        log.entries(),
        vec![
            format!("cancel by key {CLIENT} {OP} k-1 r public"),
            format!("look up after cancel {CLIENT} {call_id} public"),
        ]
    );
    assert_eq!(
        json_of(response).await["callId"],
        json!(call_id.to_string())
    );
}

#[tokio::test]
async fn a_cancel_by_key_that_finds_no_call_in_the_scope_is_404_with_the_detail_of_an_unknown_call()
{
    let mut calls = unused_calls();
    calls.cancel_by_key = Arc::new(|_, _, _, _, _| Box::pin(async { Ok(CancelResult::NotFound) }));
    let rig = rig(&the_node(), calls, unreadable());

    let response = rig
        .call(
            Method::POST,
            &format!("/v1/ops/{OP}:cancel"),
            &[],
            br#"{"idempotencyKey":"k-1"}"#,
        )
        .await;

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(json_of(response).await["detail"], json!("unknown call"));
}

#[tokio::test]
async fn a_cancel_by_key_the_node_refuses_is_answered_as_the_refusal_says() {
    let rig_refusing = |refused: fn() -> KeyCancelRefused| {
        let mut calls = unused_calls();
        calls.cancel_by_key = Arc::new(move |_, _, _, _, _| {
            let refused = refused();
            Box::pin(async move { Err(refused) })
        });
        rig(&the_node(), calls, unreadable())
    };
    let cases: [(fn() -> KeyCancelRefused, StatusCode); 3] = [
        (|| KeyCancelRefused::AnonymousParty, StatusCode::FORBIDDEN),
        (
            || KeyCancelRefused::ScopeUnresolved,
            StatusCode::BAD_REQUEST,
        ),
        (
            || {
                KeyCancelRefused::Backend(ostrel_core::responders::BackendError::Invalid {
                    detail: "the Backend is down".to_owned(),
                })
            },
            StatusCode::INTERNAL_SERVER_ERROR,
        ),
    ];
    for (refused, status) in cases {
        let rig = rig_refusing(refused);

        let response = rig
            .call(
                Method::POST,
                &format!("/v1/ops/{OP}:cancel"),
                &[],
                br#"{"idempotencyKey":"k-1"}"#,
            )
            .await;

        assert_eq!(response.status(), status);
    }
}

#[tokio::test]
async fn a_cancel_by_key_without_a_key_or_an_op_asks_the_node_nothing() {
    let rig = rig(&the_node(), unused_calls(), unreadable());

    let cases = [
        (
            format!("/v1/ops/{OP}:cancel"),
            b"{}".to_vec(),
            StatusCode::BAD_REQUEST,
        ),
        (
            format!("/v1/ops/{OP}:cancel"),
            br#"{"idempotencyKey":3}"#.to_vec(),
            StatusCode::BAD_REQUEST,
        ),
        (
            format!("/v1/ops/{OP}:cancel"),
            br#"{"idempotencyKey":"k","extra":1}"#.to_vec(),
            StatusCode::BAD_REQUEST,
        ),
        (
            "/v1/ops/not-an-op:cancel".to_owned(),
            br#"{"idempotencyKey":"k"}"#.to_vec(),
            StatusCode::NOT_FOUND,
        ),
    ];
    for (path, body, status) in cases {
        let response = rig.call(Method::POST, &path, &[], &body).await;

        assert_eq!(
            response.status(),
            status,
            "{path} {}",
            String::from_utf8_lossy(&body)
        );
    }
}

fn cancelling_stops_the_call() -> ostrel_core::call_use_cases::RequestCancelOnListener {
    Arc::new(|_, id, _, _| {
        Box::pin(async move {
            Ok(CancelResult::Stopping {
                call_id: id,
                moved: moved(),
            })
        })
    })
}

#[tokio::test]
async fn a_call_still_going_on_is_told_without_its_revision_when_the_revision_cannot_be_read() {
    let log = Log::default();
    let mut calls = unused_calls();
    calls.look_up = looking_up(vec![Ok(running(CallState::Running))], &log);
    let rig = rig(&the_node(), calls, unreadable());

    let response = rig
        .call(Method::GET, &call_path(CallId::generate()), &[], b"")
        .await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(header(&response, "deprecation"), None);
    assert_eq!(json_of(response).await["state"], json!("RUNNING"));
}

#[tokio::test]
async fn a_protobuf_status_is_given_whatever_the_revision_of_its_call_when_it_cannot_be_read() {
    let mut calls = unused_calls();
    calls.look_up = looking_up(
        vec![Ok(lookup_of(finished(OutcomeCode::Ok, b"\x0a\x03abc")))],
        &Log::default(),
    );
    let rig = rig(&the_node(), calls, unreadable());

    let response = rig
        .call(
            Method::GET,
            &call_path(CallId::generate()),
            &[("accept", "application/x-protobuf")],
            b"",
        )
        .await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(header(&response, "deprecation"), None);
    let status = CallStatus::decode(bytes_of(response).await.as_slice()).expect("a call status");
    assert_eq!(status.state(), WireState::Completed);
    assert_eq!(status.payload, b"\x0a\x03abc".to_vec());
}

#[tokio::test]
async fn an_outcome_with_nothing_to_decode_is_told_when_the_revision_cannot_be_read() {
    let mut calls = unused_calls();
    calls.look_up = looking_up(
        vec![Ok(lookup_of(finished(OutcomeCode::ResponderLost, b"")))],
        &Log::default(),
    );
    let rig = rig(&the_node(), calls, unreadable());

    let response = rig
        .call(Method::GET, &call_path(CallId::generate()), &[], b"")
        .await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        header(&response, "ostrel-outcome"),
        Some("RESPONDER_LOST".to_owned())
    );
    assert_eq!(
        json_of(response).await["outcome"]["code"],
        json!("RESPONDER_LOST")
    );
}

#[tokio::test]
async fn a_declared_error_that_cannot_be_told_is_internal_and_keeps_what_the_call_did() {
    let mut ended = finished(OutcomeCode::AppError, b"");
    ended.outcome.app_error = Some(AppError {
        r#type: "acme.orders.v1.OutOfStock".to_owned(),
        message: "none left".to_owned(),
        retryable: false,
        payload: Vec::new(),
    });
    let mut calls = unused_calls();
    calls.look_up = looking_up(vec![Ok(lookup_of(ended))], &Log::default());
    let rig = rig(&the_node(), calls, unreadable());

    let response = rig
        .call(Method::GET, &call_path(CallId::generate()), &[], b"")
        .await;

    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        header(&response, "ostrel-outcome"),
        Some("INTERNAL".to_owned())
    );
    assert_eq!(header(&response, "ostrel-attempts"), Some("1".to_owned()));
}

#[tokio::test]
async fn a_cancel_that_took_effect_is_never_told_as_a_failure_when_the_revision_cannot_be_read() {
    let call_id = CallId::generate();
    let log = Log::default();
    let mut calls = unused_calls();
    calls.cancel_on = cancelling_stops_the_call();
    calls.look_up_after_cancel =
        looking_up_after_cancel(vec![Ok(standing_answer(CallState::Running))], &log);
    let rig = rig(&the_node(), calls, unreadable());

    let response = rig
        .call(
            Method::POST,
            &format!("/v1/calls/{call_id}:cancel"),
            &[],
            b"",
        )
        .await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(header(&response, "deprecation"), None);
    assert_eq!(json_of(response).await["state"], json!("RUNNING"));
    assert_eq!(
        log.entries(),
        vec![format!("look up after cancel {CLIENT} {call_id} public")]
    );
}

#[tokio::test]
async fn a_cancel_by_key_that_took_effect_is_never_told_as_a_failure_when_the_revision_cannot_be_read()
 {
    let call_id = CallId::generate();
    let mut calls = unused_calls();
    calls.cancel_by_key = Arc::new(move |_, _, _, _, _| {
        Box::pin(async move {
            Ok(CancelResult::Stopping {
                call_id,
                moved: moved(),
            })
        })
    });
    calls.look_up_after_cancel = looking_up_after_cancel(
        vec![Ok(standing_answer(CallState::Running))],
        &Log::default(),
    );
    let rig = rig(&the_node(), calls, unreadable());

    let response = rig
        .call(
            Method::POST,
            &format!("/v1/ops/{OP}:cancel"),
            &[],
            br#"{"idempotencyKey":"k-1"}"#,
        )
        .await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        json_of(response).await["callId"],
        json!(call_id.to_string())
    );
}

#[tokio::test]
async fn a_drain_that_starts_during_a_wait_reads_the_call_once_more_and_answers_what_it_finds() {
    let log = Log::default();
    let mut calls = unused_calls();
    calls.look_up = looking_up(
        vec![
            Ok(running(CallState::Queued)),
            Ok(running(CallState::Running)),
        ],
        &log,
    );
    let rig = rig(&the_node(), calls, reading(telling(false)));
    let sent = rig
        .start(
            Method::GET,
            &call_path(CallId::generate()),
            &[("prefer", "wait=5")],
            b"",
        )
        .await;

    rig.poll.asked(1).await;
    rig.hold.asked(1).await;
    rig.drain.start();
    let response = answer_of(sent).await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_of(response).await["state"], json!("RUNNING"));
    assert_eq!(
        log.entries().len(),
        2,
        "the read once more as the drain ends the wait; nothing is cancelled"
    );
}

#[tokio::test]
async fn a_wait_that_starts_on_a_draining_node_answers_the_status_at_once() {
    let mut calls = unused_calls();
    calls.look_up = looking_up(vec![Ok(running(CallState::Running))], &Log::default());
    let rig = rig(&the_node(), calls, reading(telling(false)));
    rig.drain.start();

    let response = tokio::time::timeout(
        FAILURE_BOUND,
        rig.call(
            Method::GET,
            &call_path(CallId::generate()),
            &[("prefer", "wait=5")],
            b"",
        ),
    )
    .await
    .expect("the request is answered");

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_of(response).await["state"], json!("RUNNING"));
}

#[tokio::test]
async fn the_status_of_a_call_that_streams_is_refused_as_the_core_refuses_an_attach_to_it() {
    let call_id = CallId::generate();
    let log = Log::default();
    let mut calls = unused_calls();
    calls.look_up = looking_up(vec![Err(CallRefused::NotAttachable { call_id })], &log);
    let rig = rig(&the_node(), calls, unreadable());

    let response = rig.call(Method::GET, &call_path(call_id), &[], b"").await;

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        header(&response, "ostrel-outcome"),
        Some("REJECTED".to_owned())
    );
    let problem = json_of(response).await;
    assert_eq!(problem["outcome"]["rejectReason"], json!("UNSUPPORTED"));
    assert_eq!(
        problem["outcome"]["detailCode"],
        json!("PATTERN_UNSUPPORTED")
    );
    assert_eq!(problem["callId"], json!(call_id.to_string()));
}

#[tokio::test]
async fn a_broadcast_that_outlasted_the_sync_wait_is_read_with_its_branches_at_the_location_it_was_given()
 {
    let call_id = CallId::generate();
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
    let mut calls = unused_calls();
    calls.look_up = looking_up(vec![Ok(lookup_of(ended))], &Log::default());
    let rig = rig(&the_node(), calls, reading(telling(false)));

    let response = rig.call(Method::GET, &call_path(call_id), &[], b"").await;

    assert_eq!(response.status(), StatusCode::OK);
    let document = json_of(response).await;
    assert_eq!(document["state"], json!("COMPLETED"));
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
