//! What a person or a workload names is shown to people: one hostile text through every field the pages show of
//! what others wrote, and no page may carry it unescaped.

use axum::http::StatusCode;
use ostrel_core::audit::Paged;
use ostrel_core::call_listing::{CallsShown, CancelMark};
use ostrel_values::Ts;
use serde_json::json;

use super::pages_test::{CALL, everything, page_as, unary};
use super::test_support::*;
use crate::admin_api::test_support::scripted_read;
use crate::admin_api::{AdminReads, ReadError, calls_test, contracts_test, registrations_test};

const HOSTILE: &str = "<img src=x onerror=alert(1)>\"'javascript:alert(1)";

fn no_raw_markup(page: &str, what: &str) {
    assert!(
        !page.contains("<img src=x"),
        "{what} carries markup unescaped"
    );
    assert!(
        !page.contains("onerror=alert(1)>\""),
        "{what} carries an attribute unescaped"
    );
}

fn escaped(page: &str, what: &str) {
    assert!(
        page.contains("&#60;img src=x"),
        "{what} does not show the text escaped"
    );
}

fn hostile_reads() -> AdminReads {
    let mut record = unary();
    HOSTILE.clone_into(&mut record.init.tenant);
    HOSTILE.clone_into(&mut record.init.client_id);
    HOSTILE.clone_into(&mut record.init.idempotency_key);
    HOSTILE.clone_into(&mut record.init.user_subject);
    record.cancel = Some(CancelMark {
        requested_at: Ts::try_from(1_800_000_001_000_000).unwrap(),
        reason: HOSTILE.to_owned(),
        by: HOSTILE.to_owned(),
    });
    let mut summary =
        calls_test::summary(CALL, ostrel_core::call_listing::CallState::Running, None);
    HOSTILE.clone_into(&mut summary.tenant);
    HOSTILE.clone_into(&mut summary.client_id);
    let mut registration = registrations_test::info();
    HOSTILE.clone_into(&mut registration.registration.client_id);
    registration
        .registration
        .labels
        .insert("zone".to_owned(), HOSTILE.to_owned());
    let mut contract = contracts_test::view();
    HOSTILE.clone_into(&mut contract.pushed_by);
    let mut invalid = crate::admin_api::ops_test::view("acme.orders.v1.Orders/Ship");
    invalid.invalid_reasons = vec![HOSTILE.to_owned()];
    let audited = ostrel_core::audit::AuditRecord {
        subject: HOSTILE.to_owned(),
        client_id: HOSTILE.to_owned(),
        ip: HOSTILE.to_owned(),
        target: HOSTILE.to_owned(),
        details: vec![(HOSTILE.to_owned(), HOSTILE.to_owned())],
        ..super::pages_test::audit_record()
    };
    AdminReads {
        call: scripted_read(move || Ok(Some(record.clone()))).0,
        calls_shown: scripted_read(move || {
            Ok(CallsShown::Complete(super::pages_test::paged(vec![
                summary.clone(),
            ])))
        })
        .0,
        registrations: scripted_read(move || {
            Ok(super::pages_test::paged(vec![registration.clone()]))
        })
        .0,
        contracts: scripted_read({
            let contract = contract.clone();
            move || Ok(super::pages_test::paged(vec![contract.clone()]))
        })
        .0,
        contract: scripted_read(move || Ok(Some(contract.clone()))).0,
        ops: scripted_read({
            let invalid = invalid.clone();
            move || Ok(super::pages_test::paged(vec![invalid.clone()]))
        })
        .0,
        op: scripted_read(move || Ok(Some(invalid.clone()))).0,
        audit: scripted_read(move || {
            Ok(Paged {
                items: vec![audited.clone()],
                next: None,
            })
        })
        .0,
        ..everything()
    }
}

#[tokio::test]
async fn what_others_wrote_is_escaped_on_every_page_that_shows_it() {
    for (path, shown_here) in [
        ("/ui/calls", true),
        (&format!("/ui/calls/{CALL}") as &str, true),
        ("/ui/ops", false),
        ("/ui/ops/acme.orders.v1.Orders%2FShip", true),
        ("/ui/registrations", true),
        ("/ui/contracts", true),
        ("/ui/contracts/acme.orders.v1", true),
        ("/ui/audit", true),
        ("/ui/", false),
    ] {
        let (_h, page) = page_as(hostile_reads(), admin(), path).await;

        assert_eq!(page.status, StatusCode::OK, "{path}: {}", page.body);
        no_raw_markup(&page.body, path);
        if shown_here {
            escaped(&page.body, path);
        }
    }
}

#[tokio::test]
async fn the_text_of_a_problem_and_the_name_of_a_person_with_no_role_are_escaped() {
    let reads = AdminReads {
        calls_shown: scripted_read(|| Err(ReadError::Internal(HOSTILE.to_owned()))).0,
        ..everything()
    };
    let (_h, problem) = page_as(reads, viewer(), "/ui/calls").await;
    let h = harness().await;
    let mut browser = Browser::default();
    let no_role = h.sign_in(&mut browser, json!({"sub": HOSTILE}), None).await;

    no_raw_markup(&problem.body, "the problem page");
    no_raw_markup(&no_role.body, "the no-role page");
    assert_eq!(no_role.status, StatusCode::FORBIDDEN);
    escaped(&no_role.body, "the no-role page");
}
