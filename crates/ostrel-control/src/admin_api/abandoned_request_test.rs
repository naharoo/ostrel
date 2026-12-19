//! A request the client abandons while its write is in flight: the write is made, so it is recorded.
//! A write the Backend did not confirm: it may have been made, so it is never recorded as denied.

use std::future::Future;

use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};
use serde_json::json;

use super::*;
use crate::admin_api::test_support::{
    CapturedLog, Hold, admin_token, app_writing, delete_json, held_write, operator_token,
    post_json, unreachable_writes,
};

const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01";
const REG: &str = "r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01";
const PACKAGE: &str = "acme.orders.v1";
const REASON: &str = "the orders contract is being replaced";

/// Sends the request `send` makes over the app of `writes`, drops it once its write has begun, lets the write
/// answer, waits until the node would have nothing left to wait for, and gives the log written meanwhile.
async fn abandoned<F>(writes: AdminWrites, hold: Hold, send: impl FnOnce(Router) -> F) -> String
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    let tasks = writes.tasks.clone();
    let log = CapturedLog::default();
    let _guard = log.guard();
    let request = tokio::spawn(send(app_writing(writes)));
    hold.entered().await;
    request.abort();
    assert!(request.await.is_err_and(|lost| lost.is_cancelled()));
    hold.release();
    tasks.idle().await;
    log.text()
}

#[tokio::test]
async fn a_cancel_made_after_its_request_was_dropped_is_recorded() {
    let (cancel, hold) = held_write(|| {
        Ok(Some(CancelAnswer {
            call_id: CALL.parse().unwrap(),
            outcome: Some(Outcome {
                code: OutcomeCode::Cancelled.into(),
                executed: Executed::No.into(),
                call_id: CALL.to_owned(),
                ..Outcome::default()
            }),
            made: true,
            trace_id: String::new(),
            span_id: String::new(),
        }))
    });
    let writes = AdminWrites {
        cancel,
        ..unreachable_writes()
    };

    let audited = abandoned(writes, hold, |app| async move {
        post_json(
            app,
            &format!("/api/v1/calls/{CALL}:cancel"),
            &operator_token(),
            &json!({"reason": REASON}).to_string(),
        )
        .await
    })
    .await;

    assert!(
        audited.contains(&format!(
            "action=call.cancelled target={CALL} outcome=accepted"
        )),
        "{audited}"
    );
}

#[tokio::test]
async fn a_bulk_cancel_made_after_its_request_was_dropped_is_recorded_with_its_count() {
    let (cancel_matching, hold) = held_write(|| {
        Ok(BulkCancelled {
            cancelled: 3,
            more: false,
            failure: None,
        })
    });
    let writes = AdminWrites {
        cancel_matching,
        ..unreachable_writes()
    };

    let audited = abandoned(writes, hold, |app| async move {
        post_json(
            app,
            "/api/v1/calls:cancel",
            &operator_token(),
            &json!({"op": "acme.orders.v1.Orders/Create", "reason": REASON}).to_string(),
        )
        .await
    })
    .await;

    assert!(
        audited.contains("action=call.bulk_cancelled target=calls outcome=accepted"),
        "{audited}"
    );
    assert!(audited.contains("count=3"), "{audited}");
}

#[tokio::test]
async fn a_registration_removed_after_its_request_was_dropped_is_recorded() {
    let (remove_registration, hold) = held_write(|| {
        Ok(Some(RemovedRegistration {
            reg_id: REG.parse().unwrap(),
            client_id: "orders-app".to_owned(),
            group: "blue".to_owned(),
            ops: vec!["acme.orders.v1.Orders/Create".to_owned()],
        }))
    });
    let writes = AdminWrites {
        remove_registration,
        ..unreachable_writes()
    };

    let audited = abandoned(writes, hold, |app| async move {
        delete_json(
            app,
            &format!("/api/v1/registrations/{REG}"),
            &operator_token(),
        )
        .await
    })
    .await;

    assert!(
        audited.contains(&format!(
            "action=registration.force_removed target={REG} outcome=accepted"
        )),
        "{audited}"
    );
}

#[tokio::test]
async fn a_contract_deleted_after_its_request_was_dropped_is_recorded() {
    let (delete_contract, hold) = held_write(|| {
        Ok(ContractDeletion::Deleted {
            revision: 2,
            made: true,
        })
    });
    let writes = AdminWrites {
        delete_contract,
        ..unreachable_writes()
    };

    let audited = abandoned(writes, hold, |app| async move {
        delete_json(app, &format!("/api/v1/contracts/{PACKAGE}"), &admin_token()).await
    })
    .await;

    assert!(
        audited.contains(&format!(
            "action=contract.deleted target={PACKAGE} outcome=accepted"
        )),
        "{audited}"
    );
}
