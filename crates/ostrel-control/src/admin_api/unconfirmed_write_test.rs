//! A write the Backend did not confirm may have been applied: the answer says so and the record is not `denied`.

use axum::http::StatusCode;
use ostrel_core::call_listing::CallFilter;
use ostrel_core::operator_cancel::CancelReason;
use ostrel_proto::identifiers::{CallId, ContractPackage, RegId};
use serde_json::{Value, json};

use super::*;
use crate::admin_api::test_support::{
    CapturedLog, admin_token, app_writing, delete_json, operator_token, post_json, scripted_write,
    unreachable_writes,
};

const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01";
const REG: &str = "r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01";
const PACKAGE: &str = "acme.orders.v1";
const REASON: &str = "the orders contract is being replaced";
const DETAIL: &str =
    "the Backend did not confirm the write: it may have been applied, so check before repeating it";

fn unconfirmed<T>() -> Result<T, WriteError> {
    Err(WriteError::Unconfirmed(DETAIL.to_owned()))
}

fn assert_unconfirmed(
    status: StatusCode,
    answer: &Value,
    audited: &str,
    action: &str,
    target: &str,
) {
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(answer["type"], "urn:ostrel:control:unconfirmed");
    assert_eq!(answer["detail"], DETAIL);
    assert!(
        audited.contains(&format!(
            "action={action} target={target} outcome=unconfirmed"
        )),
        "{audited}"
    );
    assert!(!audited.contains("outcome=denied"), "{audited}");
}

#[tokio::test]
async fn an_unconfirmed_cancel_is_answered_and_recorded_as_unconfirmed() {
    let (cancel, _commands) = scripted_write::<(CallId, String, CancelReason), _>(unconfirmed);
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

    assert_unconfirmed(status, &answer, &log.text(), "call.cancelled", CALL);
}

#[tokio::test]
async fn an_unconfirmed_removal_is_answered_and_recorded_as_unconfirmed() {
    let (remove_registration, _commands) = scripted_write::<RegId, _>(unconfirmed);
    let app = app_writing(AdminWrites {
        remove_registration,
        ..unreachable_writes()
    });
    let log = CapturedLog::default();

    let (status, answer) = {
        let _guard = log.guard();
        delete_json(
            app,
            &format!("/api/v1/registrations/{REG}"),
            &operator_token(),
        )
        .await
    };

    assert_unconfirmed(
        status,
        &answer,
        &log.text(),
        "registration.force_removed",
        REG,
    );
}

#[tokio::test]
async fn an_unconfirmed_deletion_is_answered_and_recorded_as_unconfirmed() {
    let (delete_contract, _commands) = scripted_write::<ContractPackage, _>(unconfirmed);
    let app = app_writing(AdminWrites {
        delete_contract,
        ..unreachable_writes()
    });
    let log = CapturedLog::default();

    let (status, answer) = {
        let _guard = log.guard();
        delete_json(app, &format!("/api/v1/contracts/{PACKAGE}"), &admin_token()).await
    };

    assert_unconfirmed(status, &answer, &log.text(), "contract.deleted", PACKAGE);
}

#[tokio::test]
async fn a_bulk_whose_last_cancel_is_unconfirmed_ends_partial_and_says_so_even_with_nothing_counted()
 {
    for cancelled in [0, 2] {
        let (cancel_matching, _commands) =
            scripted_write::<(CallFilter, String, CancelReason, BulkProgress), _>(move || {
                Ok(BulkCancelled {
                    cancelled,
                    more: false,
                    failure: Some(WriteError::Unconfirmed(DETAIL.to_owned())),
                })
            });
        let app = app_writing(AdminWrites {
            cancel_matching,
            ..unreachable_writes()
        });
        let log = CapturedLog::default();

        let (status, answer) = {
            let _guard = log.guard();
            post_json(
                app,
                "/api/v1/calls:cancel",
                &operator_token(),
                &json!({"op": "acme.orders.v1.Orders/Create", "reason": REASON}).to_string(),
            )
            .await
        };

        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(answer["type"], "urn:ostrel:control:unconfirmed");
        assert_eq!(answer["cancelled"], cancelled);
        let audited = log.text();
        assert!(
            audited.contains("action=call.bulk_cancelled target=calls outcome=unconfirmed"),
            "{audited}"
        );
        assert!(
            audited.contains(&format!("cancelled={cancelled}")),
            "{audited}"
        );
        assert!(audited.contains(&format!("partial={DETAIL}")), "{audited}");
    }
}
