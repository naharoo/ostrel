use axum::http::{Method, StatusCode};
use ostrel_gateway_proto::identifiers::ContractPackage;
use serde_json::json;

use super::*;
use crate::admin_api::test_support::{
    CapturedLog, Commands, admin_token, app_writing, delete_json, operator_token, roleless_token,
    scripted_write, send_full, unreachable_writes, viewer_token,
};

const PACKAGE: &str = "acme.orders.v1";
const PATH: &str = "/api/v1/contracts/acme.orders.v1";
const CANCEL: &str = "acme.orders.v1.Orders/Cancel";
const CREATE: &str = "acme.orders.v1.Orders/Create";

fn deleting(
    answer: impl Fn() -> Result<ContractDeletion, WriteError> + Send + Sync + 'static,
) -> (Router, Commands<ContractPackage>) {
    let (delete_contract, commands) = scripted_write(answer);
    (
        app_writing(AdminWrites {
            delete_contract,
            ..unreachable_writes()
        }),
        commands,
    )
}

fn deleted() -> ContractDeletion {
    ContractDeletion::Deleted {
        revision: 2,
        made: true,
    }
}

#[tokio::test]
async fn an_admin_deletes_a_contract_and_is_answered_its_last_revision() {
    let (app, commands) = deleting(|| Ok(deleted()));

    let (status, answer) = delete_json(app, PATH, &admin_token()).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer, json!({"package": PACKAGE, "revision": 2}));
    assert_eq!(commands.received(), vec![PACKAGE.parse().unwrap()]);
}

#[tokio::test]
async fn the_deletion_is_audited_with_who_and_what() {
    let (app, _commands) = deleting(|| Ok(deleted()));
    let log = CapturedLog::default();

    let (_status, _answer) = {
        let _guard = log.guard();
        delete_json(app, PATH, &admin_token()).await
    };

    let audited = log.text();
    assert!(
        audited.contains(&format!(
            "surface=admin_api subject=root client_id= ip=10.0.0.1 action=contract.deleted target={PACKAGE} outcome=accepted"
        )),
        "{audited}"
    );
    assert!(audited.contains("details=revision=2"), "{audited}");
}

#[tokio::test]
async fn an_operator_a_viewer_and_a_roleless_token_are_refused_and_the_refusal_names_the_action() {
    for (token, subject, grants) in [
        (operator_token(), "olga", Some("operator")),
        (viewer_token(), "ann", Some("viewer")),
        (roleless_token(), "sam", None),
    ] {
        let (app, commands) = deleting(|| Ok(deleted()));
        let log = CapturedLog::default();

        let (status, _answer) = {
            let _guard = log.guard();
            delete_json(app, PATH, &token).await
        };

        assert_eq!(status, StatusCode::FORBIDDEN, "{subject}");
        assert_eq!(commands.received(), Vec::new(), "{subject}");
        let audited = log.text();
        assert!(audited.contains("action=control.denied"), "{audited}");
        assert!(audited.contains(&format!("subject={subject}")), "{audited}");
        if let Some(grants) = grants {
            assert!(
                audited.contains(&format!(
                    "detail=DELETE {PATH} needs the `admin` role and the bearer token grants `{grants}`"
                )),
                "{audited}"
            );
        }
    }
}

#[tokio::test]
async fn an_unknown_package_is_not_found_and_the_refusal_is_audited() {
    let (app, _commands) = deleting(|| Ok(ContractDeletion::NotFound));
    let log = CapturedLog::default();

    let (status, answer) = {
        let _guard = log.guard();
        delete_json(app, PATH, &admin_token()).await
    };

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(answer["detail"], "no contract has this package");
    let audited = log.text();
    assert!(audited.contains("action=contract.deleted"), "{audited}");
    assert!(audited.contains(&format!("target={PACKAGE}")), "{audited}");
    assert!(audited.contains("outcome=denied"), "{audited}");
    assert!(
        audited.contains("detail=no contract has this package"),
        "{audited}"
    );
}

#[tokio::test]
async fn a_malformed_package_is_not_found_and_nothing_is_deleted() {
    let (app, commands) = deleting(|| Ok(deleted()));

    let (status, answer) =
        delete_json(app, "/api/v1/contracts/Not-A-Package", &admin_token()).await;

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(answer["detail"], "no contract has this package");
    assert_eq!(commands.received(), Vec::new());
}

#[tokio::test]
async fn a_contract_whose_ops_are_in_use_is_refused_naming_them_and_the_refusal_is_audited() {
    let (app, _commands) = deleting(|| {
        Ok(ContractDeletion::InUse(vec![
            CANCEL.to_owned(),
            CREATE.to_owned(),
        ]))
    });
    let log = CapturedLog::default();

    let (status, answer) = {
        let _guard = log.guard();
        delete_json(app, PATH, &admin_token()).await
    };

    let detail = format!("the contract's ops are in use: {CANCEL}, {CREATE}");
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(answer["type"], "urn:ostrel:control:conflict");
    assert_eq!(answer["status"], 409);
    assert_eq!(answer["detail"], detail);
    assert_eq!(answer["ops"], json!([CANCEL, CREATE]));
    let audited = log.text();
    assert!(audited.contains("action=contract.deleted"), "{audited}");
    assert!(audited.contains("outcome=denied"), "{audited}");
    assert!(audited.contains(&format!("detail={detail}")), "{audited}");
}

#[tokio::test]
async fn a_contract_another_node_changed_twice_meanwhile_is_a_conflict_to_try_again() {
    let (app, _commands) = deleting(|| Ok(ContractDeletion::Conflict));

    let (status, answer) = delete_json(app, PATH, &admin_token()).await;

    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(answer["type"], "urn:ostrel:control:conflict");
    assert_eq!(
        answer["detail"],
        "another push or deletion changed the contracts twice while this one ran; try again"
    );
    assert!(answer.get("ops").is_none(), "{answer}");
}

#[tokio::test]
async fn a_deletion_the_backend_did_not_take_is_answered_as_it_failed_and_audited_as_not_done() {
    for (error, status) in [
        (
            WriteError::Unavailable("the Backend did not answer".to_owned()),
            StatusCode::SERVICE_UNAVAILABLE,
        ),
        (
            WriteError::Internal("the deletion could not be made".to_owned()),
            StatusCode::INTERNAL_SERVER_ERROR,
        ),
    ] {
        let detail = error.to_string();
        let (app, _commands) = deleting(move || Err(error.clone()));
        let log = CapturedLog::default();

        let (answered, answer) = {
            let _guard = log.guard();
            delete_json(app, PATH, &admin_token()).await
        };

        assert_eq!(answered, status);
        assert_eq!(answer["detail"], detail);
        let audited = log.text();
        assert!(audited.contains("action=contract.deleted"), "{audited}");
        assert!(audited.contains("outcome=denied"), "{audited}");
        assert!(audited.contains(&format!("detail={detail}")), "{audited}");
    }
}

#[tokio::test]
async fn the_refusal_for_ops_in_use_is_a_problem_document_by_its_content_type() {
    let (app, _commands) = deleting(|| Ok(ContractDeletion::InUse(vec![CREATE.to_owned()])));

    let (status, content_type, _text) =
        send_full(app, Method::DELETE, PATH, &admin_token(), None, None).await;

    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(content_type.as_deref(), Some("application/problem+json"));
}

#[tokio::test]
async fn a_deletion_the_backend_refuses_as_invalid_is_a_bad_request_that_says_why_and_is_audited_as_denied()
 {
    let detail = "a deletion of 33 ops is more than the 32 that its closures are bounded for";
    let (app, _commands) = deleting(move || Err(WriteError::Invalid(detail.to_owned())));
    let log = CapturedLog::default();

    let (status, answer) = {
        let _guard = log.guard();
        delete_json(app, PATH, &admin_token()).await
    };

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(answer["type"], "urn:ostrel:control:bad-request");
    assert_eq!(answer["detail"], detail);
    let audited = log.text();
    assert!(audited.contains("action=contract.deleted"), "{audited}");
    assert!(audited.contains("outcome=denied"), "{audited}");
    assert!(audited.contains(&format!("detail={detail}")), "{audited}");
}
