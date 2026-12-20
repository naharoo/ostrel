use axum::http::StatusCode;
use ostrel_gateway_proto::identifiers::RegId;
use serde_json::json;

use super::*;
use crate::admin_api::test_support::{
    CapturedLog, Commands, admin_token, app_writing, delete_json, operator_token, roleless_token,
    scripted_write, unreachable_writes, viewer_token,
};

const REG: &str = "r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01";
const PATH: &str = "/api/v1/registrations/r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01";

fn reg_id() -> RegId {
    REG.parse().unwrap()
}

fn removed() -> RemovedRegistration {
    RemovedRegistration {
        reg_id: reg_id(),
        client_id: "orders-app".to_owned(),
        group: "blue".to_owned(),
        ops: vec![
            "acme.orders.v1.Orders/Create".to_owned(),
            "acme.orders.v1.Orders/Cancel".to_owned(),
        ],
    }
}

fn removing(
    answer: impl Fn() -> Result<Option<RemovedRegistration>, WriteError> + Send + Sync + 'static,
) -> (Router, Commands<RegId>) {
    let (remove_registration, commands) = scripted_write(answer);
    (
        app_writing(AdminWrites {
            remove_registration,
            ..unreachable_writes()
        }),
        commands,
    )
}

#[tokio::test]
async fn an_operator_removes_a_registration_and_is_answered_what_was_removed() {
    let (app, commands) = removing(|| Ok(Some(removed())));

    let (status, answer) = delete_json(app, PATH, &operator_token()).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        answer,
        json!({
            "regId": REG,
            "clientId": "orders-app",
            "group": "blue",
            "ops": ["acme.orders.v1.Orders/Create", "acme.orders.v1.Orders/Cancel"],
        })
    );
    assert_eq!(commands.received(), vec![reg_id()]);
}

#[tokio::test]
async fn an_admin_may_remove_too() {
    let (app, commands) = removing(|| Ok(Some(removed())));

    let (status, _answer) = delete_json(app, PATH, &admin_token()).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(commands.received().len(), 1);
}

#[tokio::test]
async fn the_removal_is_audited_with_who_and_what() {
    let (app, _commands) = removing(|| Ok(Some(removed())));
    let log = CapturedLog::default();

    let (_status, _answer) = {
        let _guard = log.guard();
        delete_json(app, PATH, &operator_token()).await
    };

    let audited = log.text();
    assert!(
        audited.contains(&format!(
            "surface=admin_api subject=olga client_id= ip=10.0.0.1 action=registration.force_removed target={REG} outcome=accepted"
        )),
        "{audited}"
    );
    assert!(
        audited.contains(
            "details=client=orders-app; group=blue; ops=acme.orders.v1.Orders/Create,acme.orders.v1.Orders/Cancel"
        ),
        "{audited}"
    );
}

#[tokio::test]
async fn an_unknown_registration_is_not_found_and_the_refusal_is_audited() {
    let (app, _commands) = removing(|| Ok(None));
    let log = CapturedLog::default();

    let (status, answer) = {
        let _guard = log.guard();
        delete_json(app, PATH, &operator_token()).await
    };

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(answer["detail"], "no registration has this id");
    let audited = log.text();
    assert!(
        audited.contains("action=registration.force_removed"),
        "{audited}"
    );
    assert!(audited.contains(&format!("target={REG}")), "{audited}");
    assert!(audited.contains("outcome=denied"), "{audited}");
    assert!(
        audited.contains("detail=no registration has this id"),
        "{audited}"
    );
}

#[tokio::test]
async fn a_malformed_id_is_not_found_and_nothing_is_removed() {
    let (app, commands) = removing(|| Ok(Some(removed())));

    let (status, answer) = delete_json(app, "/api/v1/registrations/nope", &operator_token()).await;

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(answer["detail"], "no registration has this id");
    assert_eq!(commands.received(), Vec::new());
}

#[tokio::test]
async fn a_viewer_or_a_roleless_token_is_refused_and_the_refusal_names_the_action_and_the_target() {
    for (token, subject) in [(viewer_token(), "ann"), (roleless_token(), "sam")] {
        let (app, commands) = removing(|| Ok(Some(removed())));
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
    }
}

#[tokio::test]
async fn a_viewers_refusal_says_which_request_it_refused() {
    let (app, _commands) = removing(|| Ok(Some(removed())));
    let log = CapturedLog::default();

    let (_status, _answer) = {
        let _guard = log.guard();
        delete_json(app, PATH, &viewer_token()).await
    };

    assert!(
        log.text().contains(&format!(
            "detail=DELETE {PATH} needs the `operator` role and the bearer token grants `viewer`"
        )),
        "{}",
        log.text()
    );
}

#[tokio::test]
async fn a_removal_the_backend_did_not_take_is_answered_as_it_failed_and_audited_as_not_done() {
    for (error, status) in [
        (
            WriteError::Unavailable("the Backend did not answer".to_owned()),
            StatusCode::SERVICE_UNAVAILABLE,
        ),
        (
            WriteError::Internal("the removal could not be made".to_owned()),
            StatusCode::INTERNAL_SERVER_ERROR,
        ),
    ] {
        let detail = error.to_string();
        let (app, _commands) = removing(move || Err(error.clone()));
        let log = CapturedLog::default();

        let (answered, answer) = {
            let _guard = log.guard();
            delete_json(app, PATH, &operator_token()).await
        };

        assert_eq!(answered, status);
        assert_eq!(answer["detail"], detail);
        let audited = log.text();
        assert!(
            audited.contains("action=registration.force_removed"),
            "{audited}"
        );
        assert!(audited.contains("outcome=denied"), "{audited}");
        assert!(audited.contains(&format!("detail={detail}")), "{audited}");
    }
}
