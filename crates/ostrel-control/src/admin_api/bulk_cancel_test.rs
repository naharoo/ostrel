use axum::http::StatusCode;
use ostrel_core::call_listing::{CallFilter, CallState, StateFilter};
use ostrel_core::cancellation::CancelReason;
use ostrel_proto::identifiers::OpId;
use serde_json::json;

use super::*;
use crate::admin_api::test_support::{
    CapturedLog, Commands, admin_token, app_writing, operator_token, post_json, roleless_token,
    scripted_write, unreachable_writes, viewer_token,
};

const PATH: &str = "/api/v1/calls:cancel";
const CREATE: &str = "acme.orders.v1.Orders/Create";
const REASON: &str = "the orders contract is being replaced";

type BulkCommand = (CallFilter, String, CancelReason, BulkProgress);

fn bulk(
    answer: impl Fn() -> Result<BulkCancelled, WriteError> + Send + Sync + 'static,
) -> (Router, Commands<BulkCommand>) {
    let (cancel_matching, commands) = scripted_write(answer);
    (
        app_writing(AdminWrites {
            cancel_matching,
            ..unreachable_writes()
        }),
        commands,
    )
}

fn cancelled(count: u64) -> BulkCancelled {
    BulkCancelled {
        cancelled: count,
        more: false,
        failure: None,
    }
}

fn reason() -> CancelReason {
    CancelReason::try_from(REASON.to_owned()).unwrap()
}

fn with_reason(filter: serde_json::Value) -> String {
    let mut body = filter;
    body["reason"] = json!(REASON);
    body.to_string()
}

#[tokio::test]
async fn every_member_of_the_filter_reaches_the_write_with_the_operators_subject_and_the_reason() {
    let (app, commands) = bulk(|| Ok(cancelled(3)));
    let body = with_reason(json!({
        "op": CREATE, "client_id": "orders-app", "tenant": "acme", "state": "RUNNING",
    }));

    let (status, answer) = post_json(app, PATH, &operator_token(), &body).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer, json!({"cancelled": 3, "more": false}));
    assert_eq!(
        commands.received(),
        vec![(
            CallFilter {
                op: Some(CREATE.parse::<OpId>().unwrap()),
                client_id: Some("orders-app".to_owned()),
                tenant: Some("acme".to_owned()),
                state: Some(StateFilter::Is(CallState::Running)),
                since: None,
            },
            "control:olga".to_owned(),
            reason(),
            BulkProgress::default()
        )]
    );
}

#[tokio::test]
async fn one_member_is_a_filter_and_an_admin_may_cancel_too() {
    for (member, filter) in [
        (
            json!({"op": CREATE}),
            CallFilter {
                op: Some(CREATE.parse::<OpId>().unwrap()),
                ..CallFilter::default()
            },
        ),
        (
            json!({"client_id": "orders-app"}),
            CallFilter {
                client_id: Some("orders-app".to_owned()),
                ..CallFilter::default()
            },
        ),
        (
            json!({"tenant": "acme"}),
            CallFilter {
                tenant: Some("acme".to_owned()),
                ..CallFilter::default()
            },
        ),
        (
            json!({"state": "NON_TERMINAL"}),
            CallFilter {
                state: Some(StateFilter::NonTerminal),
                ..CallFilter::default()
            },
        ),
    ] {
        let (app, commands) = bulk(|| Ok(cancelled(0)));

        let (status, answer) =
            post_json(app, PATH, &admin_token(), &with_reason(member.clone())).await;

        assert_eq!(status, StatusCode::OK, "{member}");
        assert_eq!(answer, json!({"cancelled": 0, "more": false}), "{member}");
        assert_eq!(
            commands.received(),
            vec![(
                filter,
                "control:root".to_owned(),
                reason(),
                BulkProgress::default()
            )],
            "{member}"
        );
    }
}

#[tokio::test]
async fn a_filter_that_names_nothing_is_refused_and_the_refusal_is_audited() {
    let (app, commands) = bulk(|| Ok(cancelled(9)));
    let log = CapturedLog::default();

    let (status, answer) = {
        let _guard = log.guard();
        post_json(app, PATH, &operator_token(), &with_reason(json!({}))).await
    };

    let detail = "the request's filter names none of `op`, `client_id`, `tenant` and `state`";
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(answer["detail"], detail);
    assert_eq!(commands.received(), Vec::new());
    let audited = log.text();
    assert!(audited.contains("action=call.bulk_cancelled"), "{audited}");
    assert!(audited.contains("outcome=denied"), "{audited}");
    assert!(audited.contains(&format!("detail={detail}")), "{audited}");
}

#[tokio::test]
async fn a_body_that_is_not_a_filter_and_a_reason_is_refused_naming_what_is_wrong() {
    let too_long = json!({"op": CREATE, "reason": "x".repeat(257)}).to_string();
    for (sent, detail) in [
        ("", "the request body is not valid JSON: "),
        (
            "[]",
            "the request body is not valid JSON: it is not an object",
        ),
        (
            r#"{"op": "Orders/Create"}"#,
            "the request names no `reason`",
        ),
        (
            r#"{"op": "nope", "reason": "r"}"#,
            "the request's `op` is not an op id: ",
        ),
        (
            r#"{"op": 3, "reason": "r"}"#,
            "the request's `op` is not a string",
        ),
        (
            r#"{"tenant": "", "reason": "r"}"#,
            "the request's `tenant` is empty",
        ),
        (
            r#"{"state": "SLEEPING", "reason": "r"}"#,
            "the request's `state` is not a call state",
        ),
        (
            r#"{"clientId": "a", "reason": "r"}"#,
            "the request has an unknown field `clientId`",
        ),
        (
            r#"{"op": "acme.orders.v1.Orders/Create", "reason": 7}"#,
            "the request's `reason` is not a string",
        ),
        (
            too_long.as_str(),
            "the request's `reason` has 257 characters, more than 256",
        ),
    ] {
        let (app, commands) = bulk(|| Ok(cancelled(1)));

        let (status, answer) = post_json(app, PATH, &operator_token(), sent).await;

        assert_eq!(status, StatusCode::BAD_REQUEST, "{sent}");
        assert!(
            answer["detail"].as_str().unwrap().starts_with(detail),
            "{sent}: {answer}"
        );
        assert_eq!(commands.received(), Vec::new(), "{sent}");
    }
}

#[tokio::test]
async fn a_viewer_or_a_roleless_token_is_refused_and_the_refusal_names_the_action() {
    for (token, subject) in [(viewer_token(), "ann"), (roleless_token(), "sam")] {
        let (app, commands) = bulk(|| Ok(cancelled(1)));
        let log = CapturedLog::default();

        let (status, _answer) = {
            let _guard = log.guard();
            post_json(app, PATH, &token, &with_reason(json!({"op": CREATE}))).await
        };

        assert_eq!(status, StatusCode::FORBIDDEN, "{subject}");
        assert_eq!(commands.received(), Vec::new(), "{subject}");
        let audited = log.text();
        assert!(audited.contains("action=control.denied"), "{audited}");
        assert!(audited.contains(&format!("subject={subject}")), "{audited}");
    }
}

#[tokio::test]
async fn a_viewers_refusal_says_which_request_it_refused() {
    let (app, _commands) = bulk(|| Ok(cancelled(1)));
    let log = CapturedLog::default();

    let (_status, _answer) = {
        let _guard = log.guard();
        post_json(
            app,
            PATH,
            &viewer_token(),
            &with_reason(json!({"op": CREATE})),
        )
        .await
    };

    assert!(
        log.text().contains(
            "detail=POST /api/v1/calls:cancel needs the `operator` role and the bearer token grants `viewer`"
        ),
        "{}",
        log.text()
    );
}

#[tokio::test]
async fn the_audit_record_names_the_filter_the_count_and_the_reason() {
    let (app, _commands) = bulk(|| Ok(cancelled(3)));
    let log = CapturedLog::default();
    let body = with_reason(json!({
        "op": CREATE, "client_id": "orders-app", "tenant": "acme", "state": "RUNNING",
    }));

    let (_status, _answer) = {
        let _guard = log.guard();
        post_json(app, PATH, &operator_token(), &body).await
    };

    let audited = log.text();
    assert!(
        audited.contains(
            "surface=admin_api subject=olga client_id= ip=10.0.0.1 action=call.bulk_cancelled target=calls outcome=accepted"
        ),
        "{audited}"
    );
    assert!(
        audited.contains(&format!(
            "details=count=3; filter=op={CREATE},client_id=orders-app,tenant=acme,state=RUNNING; reason={REASON}"
        )),
        "{audited}"
    );
}

#[tokio::test]
async fn a_bulk_the_backend_stopped_midway_says_it_was_partial_and_how_many_it_cancelled() {
    let (app, _commands) = bulk(|| {
        Ok(BulkCancelled {
            cancelled: 2,
            more: false,
            failure: Some(WriteError::Unavailable(
                "the Backend did not answer".to_owned(),
            )),
        })
    });
    let log = CapturedLog::default();

    let (status, answer) = {
        let _guard = log.guard();
        post_json(
            app,
            PATH,
            &operator_token(),
            &with_reason(json!({"op": CREATE})),
        )
        .await
    };

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(answer["type"], "urn:ostrel:control:unavailable");
    assert_eq!(answer["status"], 503);
    assert_eq!(answer["detail"], "the Backend did not answer");
    assert_eq!(answer["cancelled"], 2);
    assert_eq!(answer["partial"], true);
    let audited = log.text();
    assert!(audited.contains("action=call.bulk_cancelled"), "{audited}");
    assert!(audited.contains("outcome=accepted"), "{audited}");
    assert!(
        audited.contains(&format!(
            "count=2; filter=op={CREATE}; partial=the Backend did not answer; reason={REASON}"
        )),
        "{audited}"
    );
}

#[tokio::test]
async fn a_bulk_whose_write_failed_as_a_whole_still_records_the_cancels_it_had_counted() {
    let write = crate::admin_api::Write::new(|(_filter, _by, _reason, progress): BulkCommand| {
        progress
            .counter()
            .fetch_add(3, std::sync::atomic::Ordering::SeqCst);
        Box::pin(async {
            Err::<BulkCancelled, _>(WriteError::Unavailable(
                "the Backend did not answer".to_owned(),
            ))
        })
    });
    let app = app_writing(AdminWrites {
        cancel_matching: write,
        ..unreachable_writes()
    });
    let log = CapturedLog::default();

    let (status, answer) = {
        let _guard = log.guard();
        post_json(
            app,
            PATH,
            &operator_token(),
            &with_reason(json!({"op": CREATE})),
        )
        .await
    };

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(answer["cancelled"], 3);
    assert_eq!(answer["partial"], true);
    let audited = log.text();
    assert!(audited.contains("outcome=accepted"), "{audited}");
    assert!(
        audited.contains(&format!(
            "count=3; filter=op={CREATE}; partial=the Backend did not answer; reason={REASON}"
        )),
        "{audited}"
    );
}

#[tokio::test]
async fn a_bulk_that_cancelled_nothing_before_the_backend_failed_is_not_partial() {
    let (app, _commands) = bulk(|| {
        Ok(BulkCancelled {
            cancelled: 0,
            more: false,
            failure: Some(WriteError::Internal(
                "the cancel could not be made".to_owned(),
            )),
        })
    });
    let log = CapturedLog::default();

    let (status, answer) = {
        let _guard = log.guard();
        post_json(
            app,
            PATH,
            &operator_token(),
            &with_reason(json!({"op": CREATE})),
        )
        .await
    };

    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(answer["cancelled"], 0);
    assert_eq!(answer["partial"], false);
    let audited = log.text();
    assert!(audited.contains("outcome=denied"), "{audited}");
    assert!(
        audited.contains(&format!(
            "count=0; filter=op={CREATE}; partial=the cancel could not be made; reason={REASON}"
        )),
        "{audited}"
    );
}

#[tokio::test]
async fn a_bulk_that_stopped_at_its_cap_says_matching_calls_may_remain_in_the_answer_and_the_record()
 {
    let (app, _commands) = bulk(|| {
        Ok(BulkCancelled {
            cancelled: 1_000,
            more: true,
            failure: None,
        })
    });
    let log = CapturedLog::default();

    let (status, answer) = {
        let _guard = log.guard();
        post_json(
            app,
            PATH,
            &operator_token(),
            &with_reason(json!({"op": CREATE})),
        )
        .await
    };

    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer, json!({"cancelled": 1000, "more": true}));
    let audited = log.text();
    assert_eq!(
        audited.matches("action=call.bulk_cancelled").count(),
        1,
        "{audited}"
    );
    assert!(
        audited.contains(&format!(
            "details=count=1000; filter=op={CREATE}; more=true; reason={REASON}"
        )),
        "{audited}"
    );
}

#[tokio::test]
async fn a_filter_value_with_a_comma_or_an_equals_sign_cannot_pass_for_another_member() {
    let (app, _commands) = bulk(|| Ok(cancelled(1)));
    let log = CapturedLog::default();

    let (status, _answer) = {
        let _guard = log.guard();
        post_json(
            app,
            PATH,
            &operator_token(),
            &with_reason(json!({"tenant": "acme,op=x"})),
        )
        .await
    };

    assert_eq!(status, StatusCode::OK);
    let audited = log.text();
    assert!(
        audited.contains(r"filter=tenant=acme\\,op\\=x;"),
        "{audited}"
    );
}

#[tokio::test]
async fn a_bulk_that_failed_before_any_cancel_still_records_what_it_was_asked() {
    let (app, _commands) = bulk(|| {
        Ok(BulkCancelled {
            cancelled: 0,
            more: false,
            failure: Some(WriteError::Unavailable(
                "the Backend did not answer".to_owned(),
            )),
        })
    });
    let log = CapturedLog::default();

    let (status, _answer) = {
        let _guard = log.guard();
        post_json(
            app,
            PATH,
            &operator_token(),
            &with_reason(json!({"op": CREATE})),
        )
        .await
    };

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    let audited = log.text();
    assert!(
        audited.contains("action=call.bulk_cancelled target=calls outcome=denied"),
        "{audited}"
    );
    assert!(
        audited.contains(&format!(
            "count=0; filter=op={CREATE}; partial=the Backend did not answer; reason={REASON}"
        )),
        "{audited}"
    );
}

#[tokio::test]
async fn a_bulk_whose_task_panicked_leaves_one_record_with_the_count_so_far() {
    let cancel_matching = Write::new(|(_, _, _, progress): BulkCommand| {
        progress
            .counter()
            .fetch_add(2, std::sync::atomic::Ordering::SeqCst);
        panic!("the bulk panicked after two cancels")
    });
    let app = app_writing(AdminWrites {
        cancel_matching,
        ..unreachable_writes()
    });
    let log = CapturedLog::default();

    let (status, _answer) = {
        let _guard = log.guard();
        post_json(
            app,
            PATH,
            &operator_token(),
            &with_reason(json!({"op": CREATE})),
        )
        .await
    };

    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    let audited = log.text();
    assert_eq!(
        audited.matches("action=call.bulk_cancelled").count(),
        1,
        "{audited}"
    );
    assert!(
        audited.contains(&format!(
            "count=2; filter=op={CREATE}; partial=the bulk did not finish; reason={REASON}"
        )),
        "{audited}"
    );
}
