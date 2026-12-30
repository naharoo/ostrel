use std::net::SocketAddr;
use std::num::NonZeroU32;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::header::AUTHORIZATION;
use axum::http::{Method, Request, StatusCode};
use ostrel_core::audit::AuditLog;
use ostrel_core::call_listing::{
    CallFilter, CallState, CallSummary, Cursor, Page, Paged, StateFilter,
};
use ostrel_gateway_proto::identifiers::{CallId, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    AppError, Executed, Outcome, OutcomeCode, RejectReason,
};
use ostrel_values::Ts;
use serde_json::{Value, json};
use tower::ServiceExt;

use super::*;
use crate::admin_api::test_support::assert_refused_for_want_of_a_role;
use crate::admin_api::test_support::{
    Queries, control_auth, now, operator_token, scripted_check, scripted_push, scripted_read,
    unreachable_reads, unreachable_writes, viewer_token,
};

type CallsQuery = (CallFilter, Page);

const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01";
const OTHER_CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e02";
const OP: &str = "acme.orders.v1.Orders/Create";
const SECRET: &[u8] = b"card-number-4111111111111111";

pub(crate) fn summary(call_id: &str, state: CallState, outcome: Option<Outcome>) -> CallSummary {
    CallSummary {
        call_id: call_id.parse::<CallId>().unwrap(),
        op: OP.parse::<OpId>().unwrap(),
        state,
        tenant: "acme".to_owned(),
        scope: "billing-ui".to_owned(),
        client_id: "billing-ui".to_owned(),
        admitted_at: Ts::try_from(1_800_000_000_000_000).unwrap(),
        deadline: Ts::try_from(1_800_000_030_000_000).unwrap(),
        outcome,
    }
}

fn app(
    answer: impl Fn() -> Result<Paged<CallSummary>, ReadError> + Send + Sync + 'static,
) -> (Router, Queries<CallsQuery>) {
    let (calls, queries) = scripted_read(answer);
    let (check, _) = scripted_check(|| unreachable!("no check is asked"));
    let (push, _) = scripted_push(|| unreachable!("no push is asked"));
    let router = router(AdminApiState {
        source: test_support::source(1_000, &[]),
        failures: AuthFailures::default(),
        auth: Arc::new(control_auth()),
        check,
        push,
        now: Arc::new(now),
        audit: Arc::new(AuditLog::log_only(Arc::new(|| {
            Some(Ts::try_from(1_800_000_000_000_000).unwrap())
        }))),
        writes: unreachable_writes(),
        reads: AdminReads {
            calls,
            ..unreachable_reads()
        },
    });
    (router, queries)
}

async fn get(app: Router, path: &str) -> (StatusCode, Value) {
    let token = viewer_token();
    let mut request = Request::builder()
        .method(Method::GET)
        .uri(path)
        .header(AUTHORIZATION, format!("Bearer {}", token.expose()))
        .body(Body::empty())
        .unwrap();
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([10, 0, 0, 1], 40_000))));
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, serde_json::from_slice(&body).unwrap())
}

fn first(limit: u32) -> Page {
    Page {
        after: None,
        limit: NonZeroU32::new(limit).unwrap(),
    }
}

fn nothing() -> Paged<CallSummary> {
    Paged {
        items: Vec::new(),
        next: None,
    }
}

#[tokio::test]
async fn a_calls_read_without_a_query_asks_the_first_fifty_calls_of_every_kind() {
    let (app, queries) = app(|| Ok(nothing()));

    let (status, body) = get(app, "/api/v1/calls").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({"items": []}));
    assert_eq!(queries.received(), vec![(CallFilter::default(), first(50))]);
}

#[tokio::test]
async fn an_operator_reads_calls_too_because_each_role_holds_those_below_it() {
    let (app, queries) = app(|| Ok(nothing()));
    let token = operator_token();
    let mut request = Request::builder()
        .method(Method::GET)
        .uri("/api/v1/calls")
        .header(AUTHORIZATION, format!("Bearer {}", token.expose()))
        .body(Body::empty())
        .unwrap();
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([10, 0, 0, 1], 40_000))));

    let response = app.oneshot(request).await.unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(queries.received().len(), 1);
}

#[tokio::test]
async fn every_filter_cursor_and_limit_reaches_the_read() {
    let (app, queries) = app(|| Ok(nothing()));

    let (status, _body) = get(
        app,
        &format!(
            "/api/v1/calls?op={OP}&state=RUNNING&tenant=acme&client_id=billing-ui\
             &since=1767225600000000&cursor={CALL}&limit=7"
        ),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        queries.received(),
        vec![(
            CallFilter {
                op: Some(OP.parse().unwrap()),
                client_id: Some("billing-ui".to_owned()),
                tenant: Some("acme".to_owned()),
                state: Some(StateFilter::Is(CallState::Running)),
                since: Some(Ts::try_from(1_767_225_600_000_000).unwrap()),
            },
            Page {
                after: Some(Cursor::try_from(CALL).unwrap()),
                limit: NonZeroU32::new(7).unwrap(),
            }
        )]
    );
}

#[tokio::test]
async fn a_state_is_named_as_the_wire_names_it_and_non_terminal_means_every_call_in_progress() {
    for (name, state) in [
        ("ADMITTED", StateFilter::Is(CallState::Admitted)),
        ("WAITING", StateFilter::Is(CallState::Waiting)),
        ("QUEUED", StateFilter::Is(CallState::Queued)),
        ("RUNNING", StateFilter::Is(CallState::Running)),
        ("BACKOFF", StateFilter::Is(CallState::Backoff)),
        ("COMPLETED", StateFilter::Is(CallState::Completed)),
        ("NON_TERMINAL", StateFilter::NonTerminal),
    ] {
        let (app, queries) = app(|| Ok(nothing()));

        let (status, _body) = get(app, &format!("/api/v1/calls?state={name}")).await;

        assert_eq!(status, StatusCode::OK, "{name}");
        assert_eq!(queries.received()[0].0.state, Some(state), "{name}");
    }
}

#[tokio::test]
async fn a_state_or_op_that_is_not_one_is_refused_with_the_rule_and_nothing_is_read() {
    for (query, detail) in [
        (
            "state=running",
            "the `state` must be one of ADMITTED, WAITING, QUEUED, RUNNING, BACKOFF, COMPLETED or NON_TERMINAL"
                .to_owned(),
        ),
        (
            "state=DONE",
            "the `state` must be one of ADMITTED, WAITING, QUEUED, RUNNING, BACKOFF, COMPLETED or NON_TERMINAL"
                .to_owned(),
        ),
        (
            "op=not-an-op",
            format!(
                "the `op` is not an op id: {}",
                "not-an-op".parse::<OpId>().unwrap_err()
            ),
        ),
        ("tenant=", "the query's `tenant` is empty".to_owned()),
        ("cursor=", "the query's `cursor` is empty".to_owned()),
        ("limit=0", "the `limit` must be a whole number from 1 to 500".to_owned()),
        ("op=a.b.v1.C/D&op=a.b.v1.C/E", "the query names `op` twice".to_owned()),
        ("page=2", "the query has an unknown parameter `page`".to_owned()),
    ] {
        let (app, queries) = app(|| Ok(nothing()));

        let (status, body) = get(app, &format!("/api/v1/calls?{query}")).await;

        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}");
        assert_eq!(body["detail"], detail, "{query}");
        assert_eq!(queries.received().len(), 0, "{query}");
    }
}

#[tokio::test]
async fn a_summary_is_its_fields_in_camel_case_and_a_call_in_progress_has_no_outcome() {
    let (app, _queries) = app(|| {
        Ok(Paged {
            items: vec![summary(CALL, CallState::Running, None)],
            next: Some(Cursor::try_from(CALL).unwrap()),
        })
    });

    let (status, body) = get(app, "/api/v1/calls").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({
            "items": [{
                "callId": CALL,
                "op": OP,
                "state": "RUNNING",
                "tenant": "acme",
                "scope": "billing-ui",
                "clientId": "billing-ui",
                "admittedAtUnixUs": 1_800_000_000_000_000_i64,
                "deadlineUnixUs": 1_800_000_030_000_000_i64
            }],
            "next": CALL
        })
    );
}

#[tokio::test]
async fn a_completed_call_shows_its_outcome_without_the_payload_of_an_error() {
    let outcome = Outcome {
        code: OutcomeCode::AppError.into(),
        executed: Executed::Yes.into(),
        app_error: Some(AppError {
            r#type: "acme.orders.v1.OutOfStock".to_owned(),
            payload: SECRET.to_vec(),
            retryable: true,
            message: "item 4111111111111111 is out of stock".to_owned(),
        }),
        detail: "the Responder reported an error".to_owned(),
        detail_code: "APP_ERROR_REPORTED".to_owned(),
        attempts: 2,
        ..Outcome::default()
    };
    let (app, _queries) = app(move || {
        Ok(Paged {
            items: vec![summary(CALL, CallState::Completed, Some(outcome.clone()))],
            next: None,
        })
    });

    let (status, body) = get(app, "/api/v1/calls").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["items"][0]["outcome"],
        json!({
            "code": "APP_ERROR",
            "executed": "YES",
            "appError": {"type": "acme.orders.v1.OutOfStock", "retryable": true},
            "detail": "the Responder reported an error",
            "detailCode": "APP_ERROR_REPORTED",
            "attempts": 2
        })
    );
    let text = body.to_string();
    assert!(!text.contains("4111111111111111"), "{text}");
    assert!(!text.contains("payload"), "{text}");
}

#[tokio::test]
async fn a_rejection_names_its_reason_and_an_outcome_without_one_names_none() {
    let rejected = Outcome {
        code: OutcomeCode::Rejected.into(),
        executed: Executed::No.into(),
        reject_reason: RejectReason::PermissionDenied.into(),
        detail: "not allowed".to_owned(),
        ..Outcome::default()
    };
    let (app, _queries) = app(move || {
        Ok(Paged {
            items: vec![
                summary(CALL, CallState::Completed, Some(rejected.clone())),
                summary(
                    OTHER_CALL,
                    CallState::Completed,
                    Some(Outcome {
                        code: OutcomeCode::Ok.into(),
                        executed: Executed::Yes.into(),
                        attempts: 1,
                        ..Outcome::default()
                    }),
                ),
            ],
            next: None,
        })
    });

    let (_status, body) = get(app, "/api/v1/calls").await;

    assert_eq!(
        body["items"][0]["outcome"],
        json!({
            "code": "REJECTED",
            "executed": "NO",
            "rejectReason": "PERMISSION_DENIED",
            "detail": "not allowed",
            "attempts": 0
        })
    );
    assert_eq!(
        body["items"][1]["outcome"],
        json!({"code": "OK", "executed": "YES", "attempts": 1})
    );
}

#[tokio::test]
async fn a_cursor_the_backend_refuses_is_a_bad_request() {
    let (app, _queries) = app(|| {
        Err(ReadError::Invalid(
            "the cursor was not issued by this listing".to_owned(),
        ))
    });

    let (status, body) = get(app, &format!("/api/v1/calls?cursor={CALL}")).await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["detail"], "the cursor was not issued by this listing");
}

#[tokio::test]
async fn an_outcome_code_this_node_does_not_know_is_named_by_its_number() {
    let (app, _queries) = app(|| {
        Ok(Paged {
            items: vec![summary(
                CALL,
                CallState::Completed,
                Some(Outcome {
                    code: 99,
                    executed: 98,
                    ..Outcome::default()
                }),
            )],
            next: None,
        })
    });

    let (_status, body) = get(app, "/api/v1/calls").await;

    assert_eq!(
        body["items"][0]["outcome"],
        json!({"code": "UNKNOWN_99", "executed": "UNKNOWN_98", "attempts": 0})
    );
}

#[tokio::test]
async fn a_token_that_grants_no_role_is_refused_the_calls_and_nothing_is_read() {
    let (app, queries) = app(|| Ok(nothing()));

    assert_refused_for_want_of_a_role(app, "/api/v1/calls").await;

    assert_eq!(queries.received(), Vec::new());
}

mod partial {
    use ostrel_core::call_listing::{CallsShown, ShardIndex};

    use super::*;

    fn app_of(
        whole: impl Fn() -> Result<Paged<CallSummary>, ReadError> + Send + Sync + 'static,
        shown: impl Fn() -> Result<CallsShown, ReadError> + Send + Sync + 'static,
    ) -> (Router, Queries<CallsQuery>, Queries<CallsQuery>) {
        let (calls, whole_queries) = scripted_read(whole);
        let (calls_shown, shown_queries) = scripted_read(shown);
        let (check, _) = scripted_check(|| unreachable!("no check is asked"));
        let (push, _) = scripted_push(|| unreachable!("no push is asked"));
        let router = router(AdminApiState {
            source: test_support::source(1_000, &[]),
            failures: AuthFailures::default(),
            auth: Arc::new(control_auth()),
            check,
            push,
            now: Arc::new(now),
            audit: Arc::new(AuditLog::log_only(Arc::new(|| {
                Some(Ts::try_from(1_800_000_000_000_000).unwrap())
            }))),
            writes: unreachable_writes(),
            reads: AdminReads {
                calls,
                calls_shown,
                ..unreachable_reads()
            },
        });
        (router, whole_queries, shown_queries)
    }

    fn one() -> Paged<CallSummary> {
        Paged {
            items: vec![summary(CALL, CallState::Running, None)],
            next: None,
        }
    }

    #[tokio::test]
    async fn a_read_that_does_not_ask_for_a_partial_list_reads_the_whole_one_and_has_no_such_member()
     {
        let (app, whole, shown) = app_of(|| Ok(one()), || unreachable!("no display read"));

        let (status, body) = get(app, "/api/v1/calls").await;

        assert_eq!(status, StatusCode::OK);
        assert!(body.get("incompleteShards").is_none(), "{body}");
        assert_eq!(whole.received().len(), 1);
        assert_eq!(shown.received().len(), 0);
    }

    #[tokio::test]
    async fn a_read_that_does_not_ask_for_a_partial_list_fails_as_it_always_did_while_a_shard_is_down()
     {
        let (app, _whole, _shown) = app_of(
            || Err(ReadError::Unavailable("shard 1 did not answer".to_owned())),
            || unreachable!("no display read"),
        );

        let (status, body) = get(app, "/api/v1/calls").await;

        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    }

    #[tokio::test]
    async fn a_read_that_allows_a_partial_list_names_the_shards_that_did_not_answer() {
        let (app, whole, shown) = app_of(
            || unreachable!("the whole read is not asked"),
            || {
                Ok(CallsShown::Partial {
                    shown: one(),
                    unanswered: vec![ShardIndex::new(1), ShardIndex::new(3)],
                })
            },
        );

        let (status, body) = get(app, "/api/v1/calls?partial=allow").await;

        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["incompleteShards"], json!([1, 3]));
        assert_eq!(body["items"].as_array().unwrap().len(), 1);
        assert_eq!(body["items"][0]["callId"], CALL);
        assert_eq!(body["items"][0]["state"], "RUNNING");
        assert_eq!(whole.received().len(), 0);
        assert_eq!(shown.received().len(), 1);
    }

    #[tokio::test]
    async fn a_read_that_allows_a_partial_list_says_so_when_every_shard_answered() {
        let (app, _whole, _shown) = app_of(|| unreachable!(), || Ok(CallsShown::Complete(one())));

        let (status, body) = get(app, "/api/v1/calls?partial=allow").await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["incompleteShards"], json!([]));
    }

    #[tokio::test]
    async fn a_read_that_allows_a_partial_list_still_fails_when_the_backend_does() {
        let (app, _whole, _shown) = app_of(
            || unreachable!(),
            || {
                Err(ReadError::Unavailable(
                    "the home shard did not answer".to_owned(),
                ))
            },
        );

        let (status, body) = get(app, "/api/v1/calls?partial=allow").await;

        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
        assert_eq!(body["detail"], "the home shard did not answer");
    }

    #[tokio::test]
    async fn a_partial_parameter_that_is_not_allow_is_refused_and_nothing_is_read() {
        let (app, whole, shown) = app_of(|| unreachable!(), || unreachable!());

        let (status, body) = get(app, "/api/v1/calls?partial=yes").await;

        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["detail"], "the `partial` must be `allow`");
        assert!(whole.received().is_empty() && shown.received().is_empty());
    }
}
