//! A write that changed nothing is recorded as that: the attempt was authorised and made, and had no effect.

use axum::http::StatusCode;
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};
use serde_json::json;

use super::*;
use crate::admin_api::test_support::{
    CapturedLog, admin_token, app_writing, delete_json, operator_token, post_json, scripted_write,
    unreachable_writes,
};

const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01";
const PACKAGE: &str = "acme.orders.v1";
const REASON: &str = "the orders contract is being replaced";

fn finished(made: bool) -> CancelAnswer {
    CancelAnswer {
        call_id: CALL.parse().unwrap(),
        outcome: Some(Outcome {
            code: OutcomeCode::Cancelled.into(),
            executed: Executed::No.into(),
            call_id: CALL.to_owned(),
            ..Outcome::default()
        }),
        made,
        trace_id: String::new(),
        span_id: String::new(),
    }
}

#[tokio::test]
async fn a_cancel_that_changed_the_call_is_answered_made_and_recorded_without_an_effect_detail() {
    let (cancel, _commands) = scripted_write(|| Ok(Some(finished(true))));
    let app = app_writing(AdminWrites {
        cancel,
        ..unreachable_writes()
    });
    let log = CapturedLog::default();

    let (status, answer) = {
        let _guard = log.guard();
        post_json(
            app,
            &format!("/api/v1/calls/{CALL}:cancel"),
            &operator_token(),
            &json!({"reason": REASON}).to_string(),
        )
        .await
    };

    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer["made"], true);
    let audited = log.text();
    assert!(audited.contains("outcome=accepted"), "{audited}");
    assert!(!audited.contains("effect=none"), "{audited}");
}

#[tokio::test]
async fn a_cancel_that_changed_nothing_is_answered_not_made_and_recorded_with_no_effect() {
    let (cancel, _commands) = scripted_write(|| Ok(Some(finished(false))));
    let app = app_writing(AdminWrites {
        cancel,
        ..unreachable_writes()
    });
    let log = CapturedLog::default();

    let (status, answer) = {
        let _guard = log.guard();
        post_json(
            app,
            &format!("/api/v1/calls/{CALL}:cancel"),
            &operator_token(),
            &json!({"reason": REASON}).to_string(),
        )
        .await
    };

    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer["made"], false);
    let audited = log.text();
    assert!(
        audited.contains(&format!(
            "action=call.cancelled target={CALL} outcome=accepted"
        )),
        "{audited}"
    );
    assert!(audited.contains("effect=none"), "{audited}");
    assert!(audited.contains(&format!("reason={REASON}")), "{audited}");
}

#[tokio::test]
async fn a_deletion_another_node_made_first_is_recorded_with_no_effect_and_one_this_node_made_is_not()
 {
    for (made, effect) in [(true, false), (false, true)] {
        let (delete_contract, _commands) =
            scripted_write(move || Ok(ContractDeletion::Deleted { revision: 2, made }));
        let app = app_writing(AdminWrites {
            delete_contract,
            ..unreachable_writes()
        });
        let log = CapturedLog::default();

        let (status, _answer) = {
            let _guard = log.guard();
            delete_json(app, &format!("/api/v1/contracts/{PACKAGE}"), &admin_token()).await
        };

        assert_eq!(status, StatusCode::OK);
        let audited = log.text();
        assert!(
            audited.contains(&format!(
                "action=contract.deleted target={PACKAGE} outcome=accepted"
            )),
            "{audited}"
        );
        assert_eq!(audited.contains("effect=none"), effect, "{audited}");
    }
}
