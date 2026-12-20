use std::pin::Pin;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::http::{Method, Response, StatusCode};
use futures_util::{Stream, StreamExt as _};
use ostrel_core::attachments::{Attached, Attachment, CallRefused, Polled, Reported, Waiting};
use ostrel_core::call_revision::CallTelling;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    AppError, BranchResult, Executed, Outcome, OutcomeCode, Progress,
};
use ostrel_values::Ts;
use serde_json::{Value, json};

use crate::http_calls_support::{
    Log, Rig, SSE_KEEPALIVE_INTERVAL, attaching, cancelling_unruled, finished, polling_branches,
    reading, rig, telling, unreadable, unused_calls,
};
use crate::test_support::{Node, access_token, admitted_call, calling_client, header, json_of};

const CREATE: &str = "/v1/ops/acme.orders.v1.Orders/Create";
const FAILURE_BOUND: Duration = Duration::from_secs(30);
const DEADLINE: &str = "2027-01-15T08:00:30Z";

type Chunks = Pin<Box<dyn Stream<Item = Result<Bytes, axum::Error>> + Send>>;

/// The events of a response, read one chunk at a time: the writer writes one event in each.
struct Events(Chunks);

impl Events {
    fn of(response: Response<Body>) -> Self {
        Self(Box::pin(response.into_body().into_data_stream()))
    }

    async fn raw(&mut self) -> String {
        let chunk = tokio::time::timeout(FAILURE_BOUND, self.0.next())
            .await
            .expect("an event arrives")
            .expect("the body is open")
            .expect("a chunk");
        String::from_utf8(chunk.to_vec()).expect("text")
    }

    /// The next event as its name and its JSON data.
    async fn next(&mut self) -> (String, Value) {
        let text = self.raw().await;
        let body = text
            .strip_suffix("\n\n")
            .unwrap_or_else(|| panic!("a blank line ends {text:?}"));
        let mut lines = body.split('\n');
        let name = lines
            .next()
            .and_then(|line| line.strip_prefix("event: "))
            .unwrap_or_else(|| panic!("an event, got {text:?}"))
            .to_owned();
        let data = lines
            .next()
            .and_then(|line| line.strip_prefix("data: "))
            .unwrap_or_else(|| panic!("event data, got {text:?}"));
        assert_eq!(lines.next(), None, "one data line in {text:?}");
        (name, serde_json::from_str(data).expect("JSON data"))
    }

    async fn ended(&mut self) {
        let next = tokio::time::timeout(FAILURE_BOUND, self.0.next())
            .await
            .expect("the body ends");
        assert!(next.is_none(), "the body ends, got {next:?}");
    }
}

fn the_node() -> Node {
    Node::default()
}

fn events_path(call_id: CallId) -> String {
    format!("/v1/calls/{call_id}/events")
}

async fn follow(rig: &Rig, call_id: CallId) -> Response<Body> {
    rig.call(Method::GET, &events_path(call_id), &[], b"").await
}

fn deadline() -> Ts {
    Ts::try_from(1_800_000_030_000_000).expect("an instant")
}

fn waiting(call_id: CallId) -> Attached {
    Attached::Waiting(Attachment::new(call_id, deadline()))
}

fn ended(code: OutcomeCode, response: &'static [u8]) -> Attached {
    Attached::Finished(finished(code, response))
}

fn polled(waiting: Waiting) -> Polled {
    Polled {
        branches: Vec::new(),
        waiting,
        progress: None,
    }
}

fn pending() -> Waiting {
    Waiting::Poll {
        after: Duration::from_secs(2),
    }
}

fn branch(group: &str, code: OutcomeCode, payload: &[u8]) -> BranchResult {
    BranchResult {
        group: group.to_owned(),
        outcome: Some(Outcome {
            code: code.into(),
            executed: Executed::Yes.into(),
            attempts: 1,
            ..Outcome::default()
        }),
        payload: payload.to_vec(),
    }
}

fn outcome_json(code: &str, attempts: u32) -> Value {
    json!({"code": code, "executed": "YES", "detailCode": "", "attempts": attempts})
}

fn accepted_event(call_id: CallId) -> (String, Value) {
    (
        "accepted".to_owned(),
        json!({"callId": call_id.to_string(), "deadline": DEADLINE}),
    )
}

fn final_event(document: &Value) -> (String, Value) {
    ("final".to_owned(), document.clone())
}

fn reading_telling(telling: CallTelling) -> crate::http_calls::ReadTelling {
    reading(telling)
}

#[tokio::test(start_paused = true)]
async fn a_call_nobody_has_is_not_found_and_no_stream_begins() {
    let call_id = CallId::generate();
    let log = Log::default();
    let mut calls = unused_calls();
    calls.attach = attaching(vec![Err(CallRefused::NotFound { call_id })], &log);
    let rig = rig(&the_node(), calls, unreadable());

    let response = follow(&rig, call_id).await;

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        header(&response, "content-type"),
        Some("application/problem+json".to_owned())
    );
    assert_eq!(
        log.entries(),
        vec![format!("attach legacy-batch {call_id} public None None")]
    );
}

#[tokio::test(start_paused = true)]
async fn the_events_of_a_call_that_streams_are_refused_as_the_core_refuses_an_attach_to_it() {
    let call_id = CallId::generate();
    let mut calls = unused_calls();
    calls.attach = attaching(
        vec![Err(CallRefused::NotAttachable { call_id })],
        &Log::default(),
    );
    let rig = rig(&the_node(), calls, unreadable());

    let response = follow(&rig, call_id).await;

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let problem = json_of(response).await;
    assert_eq!(problem["outcome"]["code"], json!("REJECTED"));
    assert_eq!(problem["outcome"]["rejectReason"], json!("UNSUPPORTED"));
    assert_eq!(
        problem["outcome"]["detailCode"],
        json!("PATTERN_UNSUPPORTED")
    );
    assert_eq!(problem["callId"], json!(call_id.to_string()));
}

#[tokio::test(start_paused = true)]
async fn an_id_that_names_no_call_is_not_found_without_asking_the_node() {
    let rig = rig(&the_node(), unused_calls(), unreadable());

    let response = rig
        .call(Method::GET, "/v1/calls/not-a-call/events", &[], b"")
        .await;

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test(start_paused = true)]
async fn a_call_that_ended_is_sent_its_result_as_a_final_event_and_the_body_ends() {
    let call_id = CallId::generate();
    let mut calls = unused_calls();
    calls.attach = attaching(vec![Ok(ended(OutcomeCode::Ok, b"abc"))], &Log::default());
    let rig = rig(&the_node(), calls, reading_telling(telling(false)));

    let response = follow(&rig, call_id).await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        header(&response, "content-type"),
        Some("text/event-stream".to_owned())
    );
    assert_eq!(
        header(&response, "cache-control"),
        Some("no-cache".to_owned())
    );
    let mut events = Events::of(response);
    assert_eq!(
        events.next().await,
        final_event(&json!({"outcome": outcome_json("OK", 1), "result": {"told": 3}}))
    );
    events.ended().await;
}

#[tokio::test(start_paused = true)]
async fn a_call_whose_result_is_no_longer_kept_is_sent_result_expired_as_its_final_event() {
    let call_id = CallId::generate();
    let mut calls = unused_calls();
    calls.attach = attaching(
        vec![Err(CallRefused::ResultExpired {
            call_id,
            code: OutcomeCode::Ok,
            executed: Executed::Yes,
            attempts: 2,
        })],
        &Log::default(),
    );
    let rig = rig(&the_node(), calls, unreadable());

    let response = follow(&rig, call_id).await;

    assert_eq!(response.status(), StatusCode::OK);
    let mut events = Events::of(response);
    assert_eq!(
        events.next().await,
        final_event(&json!({"outcome": {
            "code": "RESULT_EXPIRED",
            "executed": "YES",
            "detailCode": "OK",
            "attempts": 2,
            "callId": call_id.to_string(),
        }}))
    );
    events.ended().await;
}

#[tokio::test(start_paused = true)]
async fn a_refusal_that_is_no_final_outcome_of_the_call_is_answered_with_its_status() {
    let call_id = CallId::generate();
    let mut calls = unused_calls();
    calls.attach = attaching(
        vec![Err(CallRefused::NoFinalOutcome { call_id })],
        &Log::default(),
    );
    let rig = rig(&the_node(), calls, unreadable());

    let response = follow(&rig, call_id).await;

    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
}

#[tokio::test(start_paused = true)]
async fn a_cancelled_call_is_told_without_the_revision_it_ran_under() {
    let call_id = CallId::generate();
    let mut calls = unused_calls();
    calls.attach = attaching(
        vec![Ok(ended(OutcomeCode::Cancelled, b""))],
        &Log::default(),
    );
    let rig = rig(&the_node(), calls, unreadable());

    let mut events = Events::of(follow(&rig, call_id).await);

    assert_eq!(
        events.next().await,
        final_event(&json!({"outcome": outcome_json("CANCELLED", 1)}))
    );
    events.ended().await;
}

#[tokio::test(start_paused = true)]
async fn a_result_the_node_cannot_tell_is_a_final_event_of_an_internal_outcome_and_never_a_result_left_out()
 {
    let call_id = CallId::generate();
    let mut calls = unused_calls();
    calls.attach = attaching(vec![Ok(ended(OutcomeCode::Ok, b"abc"))], &Log::default());
    let rig = rig(&the_node(), calls, unreadable());

    let response = follow(&rig, call_id).await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(header(&response, "deprecation"), None);
    let mut events = Events::of(response);
    assert_eq!(
        events.next().await,
        final_event(&json!({"outcome": {
            "code": "INTERNAL",
            "executed": "YES",
            "detail": "the result of the call cannot be told",
            "detailCode": "",
            "attempts": 1,
        }}))
    );
    events.ended().await;
}

#[tokio::test(start_paused = true)]
async fn the_final_event_of_a_declared_error_carries_its_payload_told_by_the_revision() {
    let call_id = CallId::generate();
    let mut ended_with_error = finished(OutcomeCode::AppError, b"");
    ended_with_error.outcome.app_error = Some(AppError {
        r#type: "acme.orders.v1.OutOfStock".to_owned(),
        payload: vec![1],
        retryable: false,
        message: "no stock".to_owned(),
    });
    let mut calls = unused_calls();
    calls.attach = attaching(
        vec![Ok(Attached::Finished(ended_with_error))],
        &Log::default(),
    );
    let rig = rig(&the_node(), calls, reading_telling(telling(false)));

    let mut events = Events::of(follow(&rig, call_id).await);

    let (name, data) = events.next().await;
    assert_eq!(name, "final");
    assert_eq!(
        data["outcome"]["appError"],
        json!({
            "type": "acme.orders.v1.OutOfStock",
            "message": "no stock",
            "retryable": false,
            "payload": {"error": "acme.orders.v1.OutOfStock"},
        })
    );
    assert_eq!(data["outcome"]["code"], json!("APP_ERROR"));
    assert_eq!(data.get("result"), None);
}

#[tokio::test(start_paused = true)]
async fn an_op_deprecated_in_the_revision_of_the_call_says_so_on_the_stream() {
    let call_id = CallId::generate();
    let mut calls = unused_calls();
    calls.attach = attaching(vec![Ok(ended(OutcomeCode::Ok, b""))], &Log::default());
    let rig = rig(&the_node(), calls, reading_telling(telling(true)));

    let response = follow(&rig, call_id).await;

    assert_eq!(header(&response, "deprecation"), Some("true".to_owned()));
}

#[tokio::test(start_paused = true)]
async fn an_events_request_that_does_not_accept_an_event_stream_is_told_what_the_route_serves() {
    let call_id = CallId::generate();
    let rig = rig(&the_node(), unused_calls(), unreadable());

    let refused = rig
        .call(
            Method::GET,
            &events_path(call_id),
            &[("accept", "application/json")],
            b"",
        )
        .await;

    assert_eq!(refused.status(), StatusCode::NOT_ACCEPTABLE);
    let problem = json_of(refused).await;
    assert_eq!(
        problem["outcome"]["detailCode"],
        json!("ACCEPT_UNSUPPORTED")
    );
    assert_eq!(
        problem["detail"],
        json!("the events of a call are served as text/event-stream")
    );
}

#[tokio::test(start_paused = true)]
async fn an_accept_that_is_not_an_event_stream_is_not_acceptable_and_a_wildcard_is_served() {
    let call_id = CallId::generate();
    let mut calls = unused_calls();
    calls.attach = attaching(
        vec![Ok(ended(OutcomeCode::Cancelled, b""))],
        &Log::default(),
    );
    let rig = rig(&the_node(), calls, unreadable());

    let refused = rig
        .call(
            Method::GET,
            &events_path(call_id),
            &[("accept", "application/json")],
            b"",
        )
        .await;
    let wildcard = rig
        .call(
            Method::GET,
            &events_path(call_id),
            &[("accept", "*/*")],
            b"",
        )
        .await;

    assert_eq!(refused.status(), StatusCode::NOT_ACCEPTABLE);
    assert_eq!(wildcard.status(), StatusCode::OK);
    assert_eq!(
        json_of(refused).await["outcome"]["detailCode"],
        json!("ACCEPT_UNSUPPORTED")
    );
}

#[tokio::test(start_paused = true)]
async fn a_call_in_progress_is_sent_accepted_then_its_progress_and_then_its_final() {
    let call_id = CallId::generate();
    let log = Log::default();
    let mut calls = unused_calls();
    calls.attach = attaching(vec![Ok(waiting(call_id))], &log);
    calls.poll_branches = polling_branches(
        vec![
            Ok(Polled {
                branches: Vec::new(),
                waiting: pending(),
                progress: Some(Reported {
                    report: Progress {
                        percent: Some(40),
                        message: "packing".to_owned(),
                        at: None,
                    },
                    read_at: Ts::try_from(1_800_000_001_000_000).expect("an instant"),
                }),
            }),
            Ok(polled(pending())),
            Ok(polled(Waiting::Answered(finished(OutcomeCode::Ok, b"abc")))),
        ],
        &log,
    );
    let rig = rig(&the_node(), calls, reading_telling(telling(false)));

    let mut events = Events::of(follow(&rig, call_id).await);

    assert_eq!(events.next().await, accepted_event(call_id));
    assert_eq!(
        events.next().await,
        (
            "progress".to_owned(),
            json!({"percent": 40, "message": "packing"})
        )
    );
    rig.poll.asked(1).await;
    assert_eq!(rig.poll.durations(), vec![Duration::from_secs(2)]);
    rig.poll.end(0);
    assert_eq!(
        events.next().await,
        final_event(&json!({"outcome": outcome_json("OK", 1), "result": {"told": 3}}))
    );
    events.ended().await;
}

#[tokio::test(start_paused = true)]
async fn a_call_that_is_followed_is_kept_alive_each_interval_on_the_keepalive_wait() {
    let call_id = CallId::generate();
    let log = Log::default();
    let mut calls = unused_calls();
    calls.attach = attaching(vec![Ok(waiting(call_id))], &log);
    calls.poll_branches = polling_branches(vec![Ok(polled(pending()))], &log);
    let rig = rig(&the_node(), calls, unreadable());
    let mut events = Events::of(follow(&rig, call_id).await);
    assert_eq!(events.next().await, accepted_event(call_id));

    rig.keepalive.asked(1).await;
    assert_eq!(rig.keepalive.durations(), vec![SSE_KEEPALIVE_INTERVAL]);
    rig.keepalive.end(0);
    assert_eq!(events.raw().await, ": ka\n\n");
    rig.keepalive.asked(2).await;
    assert_eq!(
        rig.keepalive.durations(),
        vec![SSE_KEEPALIVE_INTERVAL, SSE_KEEPALIVE_INTERVAL]
    );
    rig.keepalive.end(1);
    assert_eq!(events.raw().await, ": ka\n\n");
}

#[tokio::test(start_paused = true)]
async fn the_branches_of_a_broadcast_that_ended_meanwhile_are_sent_in_order_before_the_final() {
    let call_id = CallId::generate();
    let log = Log::default();
    let mut calls = unused_calls();
    calls.attach = attaching(vec![Ok(waiting(call_id))], &log);
    calls.poll_branches = polling_branches(
        vec![
            Ok(Polled {
                branches: vec![branch("eu", OutcomeCode::Ok, b"a")],
                waiting: pending(),
                progress: None,
            }),
            Ok(polled(pending())),
            Ok(Polled {
                branches: vec![branch("us", OutcomeCode::Ok, b"bb")],
                waiting: Waiting::Answered(finished(OutcomeCode::Ok, b"")),
                progress: None,
            }),
        ],
        &log,
    );
    let rig = rig(&the_node(), calls, reading_telling(telling(false)));

    let mut events = Events::of(follow(&rig, call_id).await);

    assert_eq!(events.next().await, accepted_event(call_id));
    assert_eq!(
        events.next().await,
        (
            "branch".to_owned(),
            json!({"group": "eu", "outcome": outcome_json("OK", 1), "result": {"told": 1}})
        )
    );
    rig.poll.asked(1).await;
    rig.poll.end(0);
    assert_eq!(
        events.next().await,
        (
            "branch".to_owned(),
            json!({"group": "us", "outcome": outcome_json("OK", 1), "result": {"told": 2}})
        )
    );
    assert_eq!(
        events.next().await,
        final_event(&json!({"outcome": outcome_json("OK", 1), "result": {"told": 0}}))
    );
    events.ended().await;
}

#[tokio::test(start_paused = true)]
async fn a_broadcast_that_ended_is_sent_every_branch_before_its_final_which_holds_no_branch_again()
{
    let call_id = CallId::generate();
    let mut ended_broadcast = finished(OutcomeCode::Ok, b"");
    ended_broadcast.branches = vec![
        branch("eu", OutcomeCode::Ok, b"a"),
        branch("us", OutcomeCode::Cancelled, b""),
    ];
    let mut calls = unused_calls();
    calls.attach = attaching(
        vec![Ok(Attached::Finished(ended_broadcast))],
        &Log::default(),
    );
    let rig = rig(&the_node(), calls, reading_telling(telling(false)));

    let mut events = Events::of(follow(&rig, call_id).await);

    assert_eq!(
        events.next().await,
        (
            "branch".to_owned(),
            json!({"group": "eu", "outcome": outcome_json("OK", 1), "result": {"told": 1}})
        )
    );
    assert_eq!(
        events.next().await,
        (
            "branch".to_owned(),
            json!({"group": "us", "outcome": outcome_json("CANCELLED", 1)})
        )
    );
    assert_eq!(
        events.next().await,
        final_event(&json!({"outcome": outcome_json("OK", 1)}))
    );
    events.ended().await;
}

#[tokio::test(start_paused = true)]
async fn a_branch_the_node_cannot_tell_ends_the_stream_with_an_internal_final_that_keeps_what_the_call_did()
 {
    let call_id = CallId::generate();
    let log = Log::default();
    let mut calls = unused_calls();
    calls.attach = attaching(vec![Ok(waiting(call_id))], &log);
    let mut ended = finished(OutcomeCode::Ok, b"");
    ended.outcome.call_id = call_id.to_string();
    ended.outcome.attempts = 3;
    calls.poll_branches = polling_branches(
        vec![Ok(Polled {
            branches: vec![
                branch("eu", OutcomeCode::Ok, b"a"),
                branch("us", OutcomeCode::Ok, b"b"),
            ],
            waiting: Waiting::Answered(ended),
            progress: None,
        })],
        &log,
    );
    let rig = rig(&the_node(), calls, unreadable());

    let mut events = Events::of(follow(&rig, call_id).await);

    assert_eq!(events.next().await, accepted_event(call_id));
    assert_eq!(
        events.next().await,
        final_event(&json!({"outcome": {
            "code": "INTERNAL",
            "executed": "YES",
            "detail": "the result of the call cannot be told",
            "detailCode": "",
            "attempts": 3,
            "callId": call_id.to_string(),
        }}))
    );
    events.ended().await;
}

#[tokio::test(start_paused = true)]
async fn a_call_followed_again_after_it_ended_is_sent_its_final_at_once_and_the_second_connection_waits_for_nothing()
 {
    let call_id = CallId::generate();
    let log = Log::default();
    let mut calls = unused_calls();
    calls.attach = attaching(
        vec![Ok(waiting(call_id)), Ok(ended(OutcomeCode::Ok, b"abc"))],
        &log,
    );
    calls.poll_branches = polling_branches(vec![Ok(polled(pending()))], &log);
    let rig = rig(&the_node(), calls, reading_telling(telling(false)));
    let mut first = Events::of(follow(&rig, call_id).await);
    assert_eq!(first.next().await, accepted_event(call_id));
    rig.poll.asked(1).await;
    drop(first);

    let mut second = Events::of(follow(&rig, call_id).await);

    assert_eq!(
        second.next().await,
        final_event(&json!({"outcome": outcome_json("OK", 1), "result": {"told": 3}}))
    );
    second.ended().await;
    assert_eq!(
        rig.poll.durations().len(),
        1,
        "the second connection waited for nothing"
    );
}

#[tokio::test(start_paused = true)]
async fn a_call_that_cannot_be_read_while_it_is_followed_ends_with_a_final_of_the_refusal() {
    let call_id = CallId::generate();
    let log = Log::default();
    let mut calls = unused_calls();
    calls.attach = attaching(vec![Ok(waiting(call_id))], &log);
    calls.poll_branches = polling_branches(vec![Err(CallRefused::NotFound { call_id })], &log);
    let rig = rig(&the_node(), calls, unreadable());

    let mut events = Events::of(follow(&rig, call_id).await);

    assert_eq!(events.next().await, accepted_event(call_id));
    let (name, data) = events.next().await;
    assert_eq!(name, "final");
    assert_eq!(data["outcome"]["code"], json!("REJECTED"));
    assert_eq!(data["outcome"]["rejectReason"], json!("NOT_FOUND"));
    events.ended().await;
}

#[tokio::test(start_paused = true)]
async fn a_draining_node_tells_a_followed_call_to_reconnect_and_ends_the_stream() {
    let call_id = CallId::generate();
    let log = Log::default();
    let mut calls = unused_calls();
    calls.attach = attaching(vec![Ok(waiting(call_id))], &log);
    calls.poll_branches = polling_branches(vec![Ok(polled(pending()))], &log);
    let rig = rig(&the_node(), calls, unreadable());
    let mut events = Events::of(follow(&rig, call_id).await);
    assert_eq!(events.next().await, accepted_event(call_id));

    rig.drain.start();

    assert_eq!(
        events.next().await,
        (
            "reconnect".to_owned(),
            json!({"callId": call_id.to_string()})
        )
    );
    events.ended().await;
}

#[tokio::test(start_paused = true)]
async fn a_draining_node_tells_a_followed_broadcast_to_reconnect_after_the_branches_it_sent() {
    let call_id = CallId::generate();
    let log = Log::default();
    let mut calls = unused_calls();
    calls.attach = attaching(vec![Ok(waiting(call_id))], &log);
    calls.poll_branches = polling_branches(
        vec![
            Ok(Polled {
                branches: vec![branch("eu", OutcomeCode::Ok, b"a")],
                waiting: pending(),
                progress: None,
            }),
            Ok(polled(pending())),
        ],
        &log,
    );
    calls.cancel_unruled = cancelling_unruled(&log);
    let rig = rig(&the_node(), calls, reading_telling(telling(false)));
    let mut events = Events::of(follow(&rig, call_id).await);
    assert_eq!(events.next().await, accepted_event(call_id));
    assert_eq!(
        events.next().await,
        (
            "branch".to_owned(),
            json!({"group": "eu", "outcome": outcome_json("OK", 1), "result": {"told": 1}})
        )
    );

    rig.drain.start();

    assert_eq!(
        events.next().await,
        (
            "reconnect".to_owned(),
            json!({"callId": call_id.to_string()})
        )
    );
    events.ended().await;
    assert!(
        log.entries()
            .iter()
            .all(|entry| !entry.starts_with("cancel")),
        "the drain cancels nothing: {:?}",
        log.entries()
    );
}

async fn once_the_conversation_ended(rig: &Rig) {
    rig.keepalive.dropped(1).await;
}

#[tokio::test(start_paused = true)]
async fn a_client_that_left_ends_what_is_followed_for_it_and_cancels_nothing() {
    let call_id = CallId::generate();
    let log = Log::default();
    let mut calls = unused_calls();
    calls.attach = attaching(vec![Ok(waiting(call_id))], &log);
    calls.poll_branches = polling_branches(vec![Ok(polled(pending()))], &log);
    calls.cancel_unruled = cancelling_unruled(&log);
    let rig = rig(&the_node(), calls, unreadable());
    let mut events = Events::of(follow(&rig, call_id).await);
    assert_eq!(events.next().await, accepted_event(call_id));
    rig.keepalive.asked(1).await;

    drop(events);

    once_the_conversation_ended(&rig).await;
    assert_eq!(
        log.entries()
            .iter()
            .filter(|entry| entry.starts_with("cancel"))
            .count(),
        0,
        "{:?}",
        log.entries()
    );
}

#[tokio::test(start_paused = true)]
async fn an_invoke_that_asks_for_an_event_stream_is_sent_accepted_then_its_final_as_json_whatever_the_request_was()
 {
    let admitted = admitted_call();
    let call_id = admitted.call_id;
    let log = Log::default();
    let mut calls = unused_calls();
    calls.poll_branches = polling_branches(
        vec![Ok(polled(Waiting::Answered(finished(
            OutcomeCode::Ok,
            b"abc",
        ))))],
        &log,
    );
    let node = Node::default().programmed(Ok((calling_client(), admitted)));
    let rig = rig(&node, calls, reading_telling(telling(false)));

    let response = rig
        .call(
            Method::POST,
            CREATE,
            &[
                ("accept", "text/event-stream"),
                ("content-type", "application/x-protobuf"),
            ],
            b"",
        )
        .await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        header(&response, "content-type"),
        Some("text/event-stream".to_owned())
    );
    assert_eq!(
        header(&response, "ostrel-call-id"),
        Some(call_id.to_string())
    );
    let mut events = Events::of(response);
    assert_eq!(events.next().await, accepted_event(call_id));
    assert_eq!(
        events.next().await,
        final_event(&json!({"outcome": outcome_json("OK", 1), "result": {"told": 3}}))
    );
    events.ended().await;
}

#[tokio::test(start_paused = true)]
async fn an_invoke_over_an_event_stream_is_told_in_the_revision_the_call_was_admitted_under() {
    let mut admitted = admitted_call();
    admitted.deprecated = true;
    let log = Log::default();
    let mut calls = unused_calls();
    calls.poll_branches = polling_branches(
        vec![Ok(polled(Waiting::Answered(finished(
            OutcomeCode::Ok,
            b"abc",
        ))))],
        &log,
    );
    let node = Node::default().programmed(Ok((calling_client(), admitted.clone())));
    let rig = rig(
        &node,
        calls,
        crate::http_calls_support::reading_logged(telling(false), &log),
    );

    let response = rig
        .call(
            Method::POST,
            CREATE,
            &[("accept", "text/event-stream")],
            b"{}",
        )
        .await;

    assert_eq!(header(&response, "deprecation"), Some("true".to_owned()));
    let mut events = Events::of(response);
    events.next().await;
    events.next().await;
    assert_eq!(
        log.entries()
            .into_iter()
            .filter(|entry| entry.starts_with("telling"))
            .collect::<Vec<_>>(),
        vec![format!("telling op {} {}", admitted.op, admitted.revision)]
    );
}

#[tokio::test(start_paused = true)]
async fn a_followed_call_is_told_in_the_revision_its_own_record_names_and_never_the_latest() {
    let call_id = CallId::generate();
    let log = Log::default();
    let mut calls = unused_calls();
    calls.attach = attaching(vec![Ok(ended(OutcomeCode::Ok, b"abc"))], &log);
    let rig = rig(
        &the_node(),
        calls,
        crate::http_calls_support::reading_logged(telling(false), &log),
    );

    let mut events = Events::of(follow(&rig, call_id).await);
    events.next().await;

    assert_eq!(
        log.entries()
            .into_iter()
            .filter(|entry| entry.starts_with("telling"))
            .collect::<Vec<_>>(),
        vec![format!("telling call {call_id}")]
    );
}

const REFUSED_DETAIL: &str = "the user already holds the most event streams this listener allows";

/// A call that is going on and has nothing to say, which any number of follows attach to.
fn going_on(call_id: CallId, log: &Log) -> ostrel_core::call_use_cases::CallUseCases {
    let mut calls = unused_calls();
    calls.attach = attaching(vec![Ok(waiting(call_id))], log);
    calls.poll_branches = polling_branches(vec![Ok(polled(pending()))], log);
    calls.cancel_unruled = cancelling_unruled(log);
    calls
}

async fn follow_as_user(rig: &Rig, call_id: CallId) -> Response<Body> {
    let token = format!("Bearer {}", access_token().await);
    rig.call(
        Method::GET,
        &events_path(call_id),
        &[("ostrel-on-behalf-of", &token)],
        b"",
    )
    .await
}

fn attaches(log: &Log) -> Vec<String> {
    log.entries()
        .into_iter()
        .filter(|entry| entry.starts_with("attach"))
        .collect()
}

#[tokio::test(start_paused = true)]
async fn a_party_that_holds_the_cap_of_event_streams_is_refused_the_next_before_its_call_is_looked_at()
 {
    let call_id = CallId::generate();
    let log = Log::default();
    let rig = rig(
        &the_node().with_event_streams_per_user(2),
        going_on(call_id, &log),
        unreadable(),
    );

    let first = follow(&rig, call_id).await;
    let second = follow(&rig, call_id).await;
    let refused = follow(&rig, call_id).await;

    assert_eq!(first.status(), StatusCode::OK);
    assert_eq!(second.status(), StatusCode::OK);
    assert_eq!(refused.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(header(&refused, "retry-after"), Some("1".to_owned()));
    assert_eq!(
        header(&refused, "ostrel-outcome"),
        Some("THROTTLED".to_owned())
    );
    let problem = json_of(refused).await;
    assert_eq!(problem["outcome"]["code"], json!("THROTTLED"));
    assert_eq!(problem["outcome"]["executed"], json!("NO"));
    assert_eq!(problem["detail"], json!(REFUSED_DETAIL));
    assert_eq!(
        attaches(&log),
        vec![format!("attach legacy-batch {call_id} public None None"); 2]
    );
}

#[tokio::test(start_paused = true)]
async fn a_stream_the_client_left_frees_its_slot_for_the_next_follow() {
    let call_id = CallId::generate();
    let log = Log::default();
    let rig = rig(
        &the_node().with_event_streams_per_user(1),
        going_on(call_id, &log),
        unreadable(),
    );
    let first = Events::of(follow(&rig, call_id).await);
    assert_eq!(
        follow(&rig, call_id).await.status(),
        StatusCode::TOO_MANY_REQUESTS
    );

    drop(first);

    let again = follow(&rig, call_id).await;
    assert_eq!(again.status(), StatusCode::OK);
    assert_eq!(attaches(&log).len(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_stream_that_ended_with_its_call_frees_its_slot_for_the_next_follow() {
    let call_id = CallId::generate();
    let mut calls = unused_calls();
    calls.attach = attaching(vec![Ok(ended(OutcomeCode::Ok, b"abc"))], &Log::default());
    let rig = rig(
        &the_node().with_event_streams_per_user(1),
        calls,
        reading_telling(telling(false)),
    );
    let mut first = Events::of(follow(&rig, call_id).await);
    assert_eq!(
        first.next().await,
        final_event(&json!({"outcome": outcome_json("OK", 1), "result": {"told": 3}}))
    );
    first.ended().await;

    let second = follow(&rig, call_id).await;

    assert_eq!(second.status(), StatusCode::OK);
}

#[tokio::test(start_paused = true)]
async fn a_follow_that_is_refused_for_another_reason_holds_no_slot() {
    let call_id = CallId::generate();
    let mut calls = unused_calls();
    calls.attach = attaching(
        vec![
            Err(CallRefused::NotFound { call_id }),
            Err(CallRefused::NotFound { call_id }),
        ],
        &Log::default(),
    );
    let rig = rig(
        &the_node().with_event_streams_per_user(1),
        calls,
        unreadable(),
    );

    let first = follow(&rig, call_id).await;
    let second = follow(&rig, call_id).await;

    assert_eq!(first.status(), StatusCode::NOT_FOUND);
    assert_eq!(second.status(), StatusCode::NOT_FOUND);
}

#[tokio::test(start_paused = true)]
async fn a_request_that_does_not_ask_for_an_event_stream_takes_no_slot_and_is_not_refused_for_the_cap()
 {
    let call_id = CallId::generate();
    let log = Log::default();
    let rig = rig(
        &the_node().with_event_streams_per_user(1),
        going_on(call_id, &log),
        unreadable(),
    );
    let held = follow(&rig, call_id).await;

    let not_a_stream = rig
        .call(
            Method::GET,
            &events_path(call_id),
            &[("accept", "application/json")],
            b"",
        )
        .await;

    assert_eq!(held.status(), StatusCode::OK);
    assert_eq!(not_a_stream.status(), StatusCode::NOT_ACCEPTABLE);
}

#[tokio::test(start_paused = true)]
async fn a_user_and_a_client_alone_are_different_parties_and_the_cap_is_the_users_own() {
    let call_id = CallId::generate();
    let log = Log::default();
    let rig = rig(
        &the_node().with_event_streams_per_user(1),
        going_on(call_id, &log),
        unreadable(),
    );

    let user = follow_as_user(&rig, call_id).await;
    let user_again = follow_as_user(&rig, call_id).await;
    let client = follow(&rig, call_id).await;
    let client_again = follow(&rig, call_id).await;

    assert_eq!(user.status(), StatusCode::OK);
    assert_eq!(user_again.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(client.status(), StatusCode::OK);
    assert_eq!(client_again.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test(start_paused = true)]
async fn an_invoke_that_asks_for_an_event_stream_counts_against_the_cap_and_is_refused_before_it_is_admitted()
 {
    let log = Log::default();
    let mut calls = unused_calls();
    calls.poll_branches = polling_branches(vec![Ok(polled(pending()))], &log);
    let node = Node::default()
        .with_event_streams_per_user(1)
        .programmed(Ok((calling_client(), admitted_call())))
        .programmed(Ok((calling_client(), admitted_call())));
    let rig = rig(&node, calls, reading_telling(telling(false)));
    let headers = [
        ("accept", "text/event-stream"),
        ("content-type", "application/x-protobuf"),
    ];

    let first = rig.call(Method::POST, CREATE, &headers, b"").await;
    let refused = rig.call(Method::POST, CREATE, &headers, b"").await;

    assert_eq!(first.status(), StatusCode::OK);
    assert_eq!(refused.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(json_of(refused).await["detail"], json!(REFUSED_DETAIL));
    assert_eq!(node.asked().admitted.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn an_event_stream_and_a_followed_invoke_share_the_slots_of_a_user() {
    let call_id = CallId::generate();
    let log = Log::default();
    let node = Node::default()
        .with_event_streams_per_user(1)
        .programmed(Ok((calling_client(), admitted_call())));
    let rig = rig(
        &node,
        going_on(call_id, &log),
        reading_telling(telling(false)),
    );
    let held = follow(&rig, call_id).await;

    let invoke = rig
        .call(
            Method::POST,
            CREATE,
            &[
                ("accept", "text/event-stream"),
                ("content-type", "application/x-protobuf"),
            ],
            b"",
        )
        .await;

    assert_eq!(held.status(), StatusCode::OK);
    assert_eq!(invoke.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(node.asked().admitted.len(), 0);
}
