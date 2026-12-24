//! `GET /calls/{id}/payload`: what is answered, what is asked of the read, and what the audit log keeps.

use axum::Router;
use axum::http::StatusCode;
use ostrel_core::audit::BackendError;
use ostrel_core::inspection::{Clearance, Inspected, InspectionRefused, PayloadPart};
use ostrel_gateway_proto::identifiers::CallId;
use serde_json::{Value, json};

use super::*;
use crate::admin_api::test_support::assert_refused_for_want_of_a_role;
use crate::admin_api::test_support::{
    CapturedLog, Queries, admin_token, app_over, get_json, operator_token, scripted_read,
    unreachable_reads, viewer_token,
};

const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01";
const OP: &str = "acme.orders.v1.Orders/Create";

type Asked = (CallId, PayloadPart, Option<String>, Clearance);

fn path(query: &str) -> String {
    format!("/api/v1/calls/{CALL}/payload{query}")
}

pub(crate) fn shown(part: PayloadPart, error_type: Option<&str>, json: &Value) -> Inspected {
    Inspected {
        part,
        error_type: error_type.map(str::to_owned),
        json: serde_json::to_vec(json).unwrap(),
    }
}

/// The Admin API over a payload read that answers what `answer` makes of each question.
fn inspecting(
    answer: impl Fn() -> Result<Result<Inspected, InspectionRefused>, ReadError> + Send + Sync + 'static,
) -> (Router, Queries<Asked>) {
    let (payload, asked) = scripted_read(answer);
    let reads = AdminReads {
        payload,
        ..unreachable_reads()
    };
    (app_over(reads), asked)
}

fn never() -> Result<Result<Inspected, InspectionRefused>, ReadError> {
    unreachable!("a refused query reaches no read")
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "the signature is the one a scripted read answers with"
)]
fn the_request() -> Result<Result<Inspected, InspectionRefused>, ReadError> {
    Ok(Ok(shown(
        PayloadPart::Request,
        None,
        &json!({"sku": "A-1", "quantity": 3}),
    )))
}

#[tokio::test]
async fn an_admin_is_shown_the_payload_the_read_answers_and_the_read_is_asked_the_call_and_the_part()
 {
    let (app, asked) = inspecting(the_request);

    let (status, body) = get_json(app, &path("?part=request"), &admin_token()).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({"callId": CALL, "part": "request", "payload": {"sku": "A-1", "quantity": 3}})
    );
    assert_eq!(
        asked.received(),
        [(
            CALL.parse().unwrap(),
            PayloadPart::Request,
            None,
            Clearance::Admin
        )]
    );
}

#[tokio::test]
async fn a_result_that_is_a_declared_error_is_shown_with_its_type() {
    let (app, asked) = inspecting(|| {
        Ok(Ok(shown(
            PayloadPart::Result,
            Some("acme.orders.v1.OutOfStock"),
            &json!({"sku": "A-1"}),
        )))
    });

    let (status, body) = get_json(app, &path("?part=result"), &admin_token()).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({
            "callId": CALL,
            "part": "result",
            "type": "acme.orders.v1.OutOfStock",
            "payload": {"sku": "A-1"}
        })
    );
    assert_eq!(asked.received()[0].1, PayloadPart::Result);
}

#[tokio::test]
async fn the_role_of_the_asker_is_what_the_read_is_asked_with() {
    for (who, token, clearance) in [
        ("an admin", admin_token(), Clearance::Admin),
        ("an operator", operator_token(), Clearance::NotAdmin),
        ("a viewer", viewer_token(), Clearance::NotAdmin),
    ] {
        let (app, asked) = inspecting(the_request);

        let _answer = get_json(app, &path("?part=request"), &token).await;

        assert_eq!(
            asked.received(),
            [(CALL.parse().unwrap(), PayloadPart::Request, None, clearance)],
            "{who}"
        );
    }
}

#[tokio::test]
async fn an_asker_that_is_not_an_admin_is_refused_with_the_problem_of_a_refusal_and_is_audited_with_the_part()
 {
    let (app, _asked) = inspecting(|| Ok(Err(InspectionRefused::NotAdmin)));
    let log = CapturedLog::default();

    let (status, body) = {
        let _guard = log.guard();
        get_json(app, &path("?part=result"), &operator_token()).await
    };

    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body,
        json!({
            "type": "urn:ostrel:control:forbidden",
            "title": "Forbidden",
            "status": 403,
            "detail": "inspecting a payload needs the admin role",
            "ok": false,
            "errors": [],
            "warnings": []
        })
    );
    let audited = log.text();
    assert!(
        audited.contains(&format!(
            "surface=admin_api subject=olga client_id= ip=10.0.0.1 action=payload.viewed target={CALL} outcome=denied"
        )),
        "{audited}"
    );
    assert!(
        audited.contains("details=detail=inspecting a payload needs the admin role; part=result"),
        "{audited}"
    );
}

#[tokio::test]
async fn a_payload_that_is_shown_is_audited_as_viewed_by_who_saw_it_with_the_part() {
    let (app, _asked) = inspecting(the_request);
    let log = CapturedLog::default();

    let (status, _body) = {
        let _guard = log.guard();
        get_json(app, &path("?part=request"), &admin_token()).await
    };

    assert_eq!(status, StatusCode::OK);
    let audited = log.text();
    assert!(
        audited.contains(&format!(
            "surface=admin_api subject=root client_id= ip=10.0.0.1 action=payload.viewed target={CALL} outcome=accepted"
        )),
        "{audited}"
    );
    assert!(audited.contains("details=part=request"), "{audited}");
    assert!(
        !audited.contains("A-1"),
        "the record of a view names no payload: {audited}"
    );
}

type Row = (
    InspectionRefused,
    u16,
    &'static str,
    &'static str,
    &'static str,
);

/// Every refusal of the read with the problem it is answered with: status, type, title and detail.
fn refusal_rows() -> Vec<Row> {
    let mut rows = broadcast_refusal_rows();
    rows.extend(other_refusal_rows());
    rows
}

/// The refusals that concern a Broadcast and its branches.
fn broadcast_refusal_rows() -> Vec<Row> {
    vec![
        (
            InspectionRefused::Broadcast,
            409,
            "conflict",
            "Conflict",
            "the result of a Broadcast is the results of its branches: name a branch",
        ),
        (
            InspectionRefused::NotABroadcast,
            409,
            "conflict",
            "Conflict",
            "the call is not a Broadcast, so it has no branches",
        ),
        (
            InspectionRefused::NoSuchBranch {
                group: "asia".to_owned(),
            },
            404,
            "not-found",
            "Not found",
            "the Broadcast has no branch for the group `asia`",
        ),
    ]
}

fn other_refusal_rows() -> Vec<Row> {
    vec![
        (
            InspectionRefused::NotInspectable { op: OP.to_owned() },
            403,
            "forbidden",
            "Forbidden",
            "the op acme.orders.v1.Orders/Create is not inspectable in the revision the call ran under",
        ),
        (
            InspectionRefused::NoSuchCall,
            404,
            "not-found",
            "Not found",
            "no call has this id",
        ),
        (
            InspectionRefused::RequestGone,
            409,
            "conflict",
            "Conflict",
            "the request of a call that has ended is no longer kept",
        ),
        (
            InspectionRefused::ResultPending,
            409,
            "conflict",
            "Conflict",
            "the call has not ended, so it has no result yet",
        ),
        (
            InspectionRefused::ResultExpired,
            409,
            "conflict",
            "Conflict",
            "the call no longer keeps its result",
        ),
        (
            InspectionRefused::NoResult,
            409,
            "conflict",
            "Conflict",
            "the call ended with neither a response nor a declared error to show",
        ),
        (
            InspectionRefused::StreamItems,
            409,
            "conflict",
            "Conflict",
            "stream items are never shown",
        ),
        (
            InspectionRefused::Unreadable(
                "revision 2 of acme.orders.v1.Orders/Create cannot be read".to_owned(),
            ),
            409,
            "conflict",
            "Conflict",
            "the payload cannot be shown: revision 2 of acme.orders.v1.Orders/Create cannot be read",
        ),
        (
            InspectionRefused::KeyUnavailable { transient: true },
            503,
            "unavailable",
            "Unavailable",
            "the key for the payload is unavailable",
        ),
        (
            InspectionRefused::KeyUnavailable { transient: false },
            503,
            "unavailable",
            "Unavailable",
            "the key for the payload is unavailable",
        ),
        (
            InspectionRefused::Backend(BackendError::Conflict {
                detail: "internal detail of the Backend".to_owned(),
            }),
            503,
            "unavailable",
            "Unavailable",
            "the Backend could not be read",
        ),
    ]
}

#[tokio::test]
async fn every_refusal_of_the_read_is_its_problem_and_is_audited_as_denied_with_the_part() {
    for (refusal, status, kind, title, detail) in refusal_rows() {
        let case = refusal.to_string();
        let slot = std::sync::Mutex::new(Some(refusal));
        let (app, _asked) =
            inspecting(move || Ok(Err(slot.lock().unwrap().take().expect("asked once"))));
        let log = CapturedLog::default();

        let (answered, body) = {
            let _guard = log.guard();
            get_json(app, &path("?part=request"), &admin_token()).await
        };

        assert_eq!(answered.as_u16(), status, "{case}");
        assert_eq!(
            body,
            json!({
                "type": format!("urn:ostrel:control:{kind}"),
                "title": title,
                "status": status,
                "detail": detail,
                "ok": false,
                "errors": [],
                "warnings": []
            }),
            "{case}"
        );
        let audited = log.text();
        assert!(
            audited.contains(&format!(
                "action=payload.viewed target={CALL} outcome=denied"
            )) && audited.contains(&format!("details=detail={detail}; part=request")),
            "{case}: {audited}"
        );
        assert!(
            !audited.contains("internal detail of the Backend"),
            "{case}: {audited}"
        );
    }
}

#[tokio::test]
async fn a_read_that_fails_is_the_problem_of_its_failure_and_is_audited_as_denied() {
    let (app, _asked) = inspecting(|| {
        Err(ReadError::Unavailable(
            "the Backend did not answer".to_owned(),
        ))
    });
    let log = CapturedLog::default();

    let (status, body) = {
        let _guard = log.guard();
        get_json(app, &path("?part=request"), &admin_token()).await
    };

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["detail"], "the Backend did not answer");
    let audited = log.text();
    assert!(
        audited.contains(&format!(
            "action=payload.viewed target={CALL} outcome=denied"
        )),
        "{audited}"
    );
}

#[tokio::test]
async fn a_query_that_names_no_part_is_refused_before_the_read_and_audited_as_denied() {
    for (case, query, detail) in [
        ("no part", "", "the query needs `part`"),
        ("an empty part", "?part=", "the query's `part` is empty"),
        (
            "a part that is none",
            "?part=body",
            "the `part` must be `request` or `result`",
        ),
        (
            "a part named twice",
            "?part=request&part=result",
            "the query names `part` twice",
        ),
        (
            "another parameter",
            "?part=request&reveal=1",
            "the query has an unknown parameter `reveal`",
        ),
        (
            "a limit",
            "?part=result&limit=5",
            "the query has an unknown parameter `limit`",
        ),
    ] {
        let (app, asked) = inspecting(never);
        let log = CapturedLog::default();

        let (status, body) = {
            let _guard = log.guard();
            get_json(app, &path(query), &admin_token()).await
        };

        assert_eq!(status, StatusCode::BAD_REQUEST, "{case}");
        assert_eq!(body["type"], "urn:ostrel:control:bad-request", "{case}");
        assert_eq!(body["detail"], detail, "{case}");
        assert!(asked.received().is_empty(), "{case}");
        let audited = log.text();
        assert!(
            audited.contains(&format!(
                "action=payload.viewed target={CALL} outcome=denied"
            )),
            "{case}: {audited}"
        );
        assert!(
            audited.contains(&format!("details=detail={detail}")),
            "{case}: {audited}"
        );
    }
}

#[tokio::test]
async fn an_id_that_is_no_call_id_is_a_404_before_the_read_and_is_audited_as_denied() {
    let (app, asked) = inspecting(never);
    let log = CapturedLog::default();

    let (status, body) = {
        let _guard = log.guard();
        get_json(
            app,
            "/api/v1/calls/not-a-call/payload?part=request",
            &admin_token(),
        )
        .await
    };

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["detail"], "no call has this id");
    assert_eq!(asked.received(), Vec::<Asked>::new());
    let audited = log.text();
    assert!(
        audited.contains("action=payload.viewed target=not-a-call outcome=denied"),
        "{audited}"
    );
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "the signature is the one a scripted read answers with"
)]
fn the_result_of_a_branch() -> Result<Result<Inspected, InspectionRefused>, ReadError> {
    Ok(Ok(shown(
        PayloadPart::Result,
        None,
        &json!({"region": "asia"}),
    )))
}

#[tokio::test]
async fn an_admin_is_shown_the_result_of_the_branch_the_query_names_and_the_read_is_asked_for_that_branch()
 {
    let (app, asked) = inspecting(the_result_of_a_branch);

    let (status, body) = get_json(app, &path("?part=result&branch=asia"), &admin_token()).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({"callId": CALL, "part": "result", "branch": "asia", "payload": {"region": "asia"}})
    );
    assert_eq!(
        asked.received(),
        [(
            CALL.parse().unwrap(),
            PayloadPart::Result,
            Some("asia".to_owned()),
            Clearance::Admin
        )]
    );
}

#[tokio::test]
async fn a_branch_that_is_shown_is_audited_with_the_part_and_the_branch() {
    let (app, _asked) = inspecting(the_result_of_a_branch);
    let log = CapturedLog::default();

    let (status, _body) = {
        let _guard = log.guard();
        get_json(app, &path("?part=result&branch=asia"), &admin_token()).await
    };

    assert_eq!(status, StatusCode::OK);
    let audited = log.text();
    assert!(
        audited.contains(&format!(
            "action=payload.viewed target={CALL} outcome=accepted"
        )) && audited.contains("details=branch=asia; part=result"),
        "{audited}"
    );
}

#[tokio::test]
async fn a_branch_that_is_refused_by_the_read_is_audited_with_the_part_and_the_branch() {
    let (app, _asked) = inspecting(|| {
        Ok(Err(InspectionRefused::NoSuchBranch {
            group: "asia".to_owned(),
        }))
    });
    let log = CapturedLog::default();

    let (status, body) = {
        let _guard = log.guard();
        get_json(app, &path("?part=result&branch=asia"), &admin_token()).await
    };

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        body["detail"],
        "the Broadcast has no branch for the group `asia`"
    );
    let audited = log.text();
    assert!(
        audited.contains(
            "details=branch=asia; detail=the Broadcast has no branch for the group `asia`; part=result"
        ),
        "{audited}"
    );
}

#[tokio::test]
async fn a_branch_that_cannot_be_read_is_refused_before_the_read_and_audited_as_denied() {
    for (case, query, detail) in [
        (
            "a branch of the request",
            "?part=request&branch=asia",
            "the `branch` names a branch of a result: it goes with `part=result`",
        ),
        (
            "an empty branch",
            "?part=result&branch=",
            "the query's `branch` is empty",
        ),
        (
            "a branch that is no group name",
            "?part=result&branch=Not%20A%20Group",
            "the `branch` is not a group name: Not A Group",
        ),
        (
            "a branch named twice",
            "?part=result&branch=asia&branch=eu",
            "the query names `branch` twice",
        ),
    ] {
        let (app, asked) = inspecting(never);
        let log = CapturedLog::default();

        let (status, body) = {
            let _guard = log.guard();
            get_json(app, &path(query), &admin_token()).await
        };

        assert_eq!(status, StatusCode::BAD_REQUEST, "{case}");
        assert_eq!(body["detail"], detail, "{case}");
        assert!(asked.received().is_empty(), "{case}");
        let audited = log.text();
        assert!(
            audited.contains(&format!(
                "action=payload.viewed target={CALL} outcome=denied"
            )) && audited.contains(&format!("detail={detail}")),
            "{case}: {audited}"
        );
    }
}

#[tokio::test]
async fn a_token_that_grants_no_role_is_refused_the_payload_and_nothing_is_read() {
    let (app, asked) = inspecting(never);

    assert_refused_for_want_of_a_role(app, &path("?part=request")).await;

    assert_eq!(asked.received(), Vec::new());
}
