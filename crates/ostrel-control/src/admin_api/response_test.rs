use axum::http::StatusCode;
use ostrel_registry::pipeline::{ContractProblem, PipelineErrorKind};
use serde_json::json;

use super::*;

#[test]
fn a_contract_response_names_the_revision_the_content_hash_the_errors_the_warnings_and_the_diff_summary()
 {
    let response = ContractResponse {
        ok: true,
        revision: Some(3),
        content_hash: "sha256:abc".to_owned(),
        errors: Vec::new(),
        warnings: vec![ProblemBody {
            path: "acme.orders.v1.Orders/Create".to_owned(),
            code: "REDELIVERIES_ALO_ONLY".to_owned(),
            message: "max_redeliveries is ignored with AT_MOST_ONCE delivery".to_owned(),
        }],
        diff_summary: "compatible with revision 2".to_owned(),
    };

    assert_eq!(
        serde_json::to_value(&response).unwrap(),
        json!({
            "ok": true,
            "revision": 3,
            "content_hash": "sha256:abc",
            "errors": [],
            "warnings": [{
                "path": "acme.orders.v1.Orders/Create",
                "code": "REDELIVERIES_ALO_ONLY",
                "message": "max_redeliveries is ignored with AT_MOST_ONCE delivery",
            }],
            "diff_summary": "compatible with revision 2",
        })
    );
}

#[test]
fn a_contract_response_without_a_revision_leaves_it_out() {
    let response = ContractResponse {
        ok: true,
        revision: None,
        content_hash: "sha256:abc".to_owned(),
        errors: Vec::new(),
        warnings: Vec::new(),
        diff_summary: "first revision".to_owned(),
    };

    assert_eq!(
        serde_json::to_value(&response).unwrap(),
        json!({
            "ok": true,
            "content_hash": "sha256:abc",
            "errors": [],
            "warnings": [],
            "diff_summary": "first revision",
        })
    );
}

#[test]
fn a_problem_response_names_the_type_the_title_the_status_the_detail_and_the_problems() {
    let response = ProblemResponse {
        kind: "urn:ostrel:control:contract-rejected".to_owned(),
        title: "Contract rejected".to_owned(),
        status: 422,
        detail: "the contract does not satisfy the registry's rules".to_owned(),
        ok: false,
        errors: vec![ProblemBody {
            path: "acme.orders.v1.Orders/Create".to_owned(),
            code: "ALO_REQUIRES_UNARY".to_owned(),
            message: "at_least_once requires a unary exchange pattern".to_owned(),
        }],
        warnings: Vec::new(),
    };

    assert_eq!(
        serde_json::to_value(&response).unwrap(),
        json!({
            "type": "urn:ostrel:control:contract-rejected",
            "title": "Contract rejected",
            "status": 422,
            "detail": "the contract does not satisfy the registry's rules",
            "ok": false,
            "errors": [{
                "path": "acme.orders.v1.Orders/Create",
                "code": "ALO_REQUIRES_UNARY",
                "message": "at_least_once requires a unary exchange pattern",
            }],
            "warnings": [],
        })
    );
}

#[test]
fn a_problem_body_carries_the_path_the_code_and_the_message() {
    let body = ProblemBody::from(&ContractProblem {
        path: "acme.orders.v1.Orders/Create".to_owned(),
        code: "NOT_OWNER",
        message: "the registry.ownership rule does not allow pushing acme.orders.v1".to_owned(),
    });

    assert_eq!(
        serde_json::to_value(&body).unwrap(),
        json!({
            "path": "acme.orders.v1.Orders/Create",
            "code": "NOT_OWNER",
            "message": "the registry.ownership rule does not allow pushing acme.orders.v1",
        })
    );
}

#[test]
fn a_failure_of_every_kind_answers_with_its_own_problem() {
    let cases = [
        (
            PipelineErrorKind::Rejected,
            CONTRACT_REJECTED,
            "Contract rejected",
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            PipelineErrorKind::Denied,
            FORBIDDEN,
            "Forbidden",
            StatusCode::FORBIDDEN,
        ),
        (
            PipelineErrorKind::Conflict,
            CONFLICT,
            "Conflict",
            StatusCode::CONFLICT,
        ),
        (
            PipelineErrorKind::Unavailable,
            UNAVAILABLE,
            "Unavailable",
            StatusCode::SERVICE_UNAVAILABLE,
        ),
        (
            PipelineErrorKind::Internal,
            INTERNAL,
            "Internal error",
            StatusCode::INTERNAL_SERVER_ERROR,
        ),
    ];

    for (kind, problem_type, title, status) in cases {
        let problem = problem_for_kind(kind, "the detail".to_owned());

        assert_eq!(problem.kind, problem_type);
        assert_eq!(problem.title, title);
        assert_eq!(problem.status, status.as_u16());
        assert_eq!(problem.detail, "the detail");
        assert!(!problem.ok);
    }
}

#[test]
fn a_write_the_backend_did_not_confirm_is_a_503_that_says_it_may_have_been_applied() {
    let problem = write_problem(&WriteError::Unconfirmed(
        "the Backend did not confirm the cancel: it may have been applied, so check before repeating it"
            .to_owned(),
    ));

    assert_eq!(problem.status, 503);
    assert_eq!(problem.kind, "urn:ostrel:control:unconfirmed");
    assert_eq!(problem.title, "Unconfirmed");
    assert_eq!(
        problem.detail,
        "the Backend did not confirm the cancel: it may have been applied, so check before repeating it"
    );
}
