//! The actions: each is the write the Admin API makes, asked in process, audited with the surface `ui`, shown in
//! place with what it did or why it did not, and refused to a role that lacks it.

use axum::http::{Method, StatusCode};
use ostrel_core::call_listing::{CallFilter, CallState};
use ostrel_core::cancellation::CancelReason;
use ostrel_core::inspection::{Inspected, InspectionRefused, PayloadPart};
use ostrel_gateway_proto::identifiers::{CallId, ContractPackage, RegId};
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};
use serde_json::json;

use super::test_support::*;
use crate::admin_api::test_support::{
    Commands, Queries, scripted_read, scripted_write, unreachable_writes,
};
use crate::admin_api::{
    AdminReads, AdminWrites, BulkCancelled, BulkProgress, CancelAnswer, ContractDeletion,
    ReadError, RemovedRegistration, WriteError,
};
use crate::admin_api::{call_detail_test, payload_test};

const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01";
const REG: &str = "r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01";
const REASON: &str = "the orders contract is being replaced";

fn call_id() -> CallId {
    CALL.parse().unwrap()
}

fn cancelled() -> CancelAnswer {
    CancelAnswer {
        call_id: call_id(),
        outcome: Some(Outcome {
            code: OutcomeCode::Cancelled as i32,
            executed: Executed::No as i32,
            ..Outcome::default()
        }),
        made: true,
        trace_id: String::new(),
        span_id: String::new(),
    }
}

fn stopping() -> CancelAnswer {
    CancelAnswer {
        outcome: None,
        ..cancelled()
    }
}

type Cancel = (CallId, String, CancelReason);

struct Scripted {
    reads: AdminReads,
    writes: AdminWrites,
}

fn cancelling(
    answer: impl Fn() -> Result<Option<CancelAnswer>, WriteError> + Send + Sync + 'static,
) -> (Scripted, Commands<Cancel>) {
    let (cancel, commands) = scripted_write(answer);
    (
        Scripted {
            reads: quiet_reads(),
            writes: AdminWrites {
                cancel,
                ..unreachable_writes()
            },
        },
        commands,
    )
}

async fn post(
    scripted: Scripted,
    claims: serde_json::Value,
    page: &str,
    path: &str,
    form: &[(&str, &str)],
) -> (Harness, Reply) {
    let h = harness_over(scripted.reads, scripted.writes).await;
    let mut browser = Browser::default();
    h.sign_in(&mut browser, claims, None).await;
    let token = csrf_token_of(&browser.get(&h.app, page).await.body);
    let mut fields: Vec<(&str, &str)> = vec![("csrf_token", &token)];
    fields.extend_from_slice(form);
    let reply = browser
        .post_form(&h.app, path, Some(PUBLIC_URL), &fields)
        .await;
    (h, reply)
}

/// A page that reads nothing, so that a test of a write need script no read: the not-found page of the UI.
const SHELL: &str = "/ui/no-such-page";

fn cancel_path() -> String {
    format!("/ui/calls/{CALL}/cancel")
}

#[tokio::test]
async fn an_operators_cancel_reaches_the_write_with_their_subject_and_the_reason_and_is_shown_in_place()
 {
    let (scripted, commands) = cancelling(|| Ok(Some(cancelled())));

    let (_h, reply) = post(
        scripted,
        operator(),
        SHELL,
        &cancel_path(),
        &[("reason", REASON)],
    )
    .await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(
        commands.received(),
        vec![(
            call_id(),
            "control:ann".to_owned(),
            CancelReason::try_from(REASON.to_owned()).unwrap()
        )]
    );
    assert!(reply.body.contains("callout-ok"), "{}", reply.body);
    assert!(
        reply.body.contains("Cancelled") && reply.body.contains("CANCELLED"),
        "{}",
        reply.body
    );
    assert_eq!(reply.header("cache-control"), Some("no-store"));
}

#[tokio::test]
async fn a_cancel_of_a_call_that_is_stopping_says_it_was_asked_to_stop() {
    let (scripted, _commands) = cancelling(|| Ok(Some(stopping())));

    let (_h, reply) = post(
        scripted,
        operator(),
        SHELL,
        &cancel_path(),
        &[("reason", REASON)],
    )
    .await;

    assert!(reply.body.contains("Cancel requested"), "{}", reply.body);
}

#[tokio::test]
async fn a_cancel_is_audited_with_the_surface_ui_and_the_subject() {
    let (scripted, _commands) = cancelling(|| Ok(Some(cancelled())));
    let h = harness_over(scripted.reads, scripted.writes).await;
    let guard = h.log.guard();
    let mut browser = Browser::default();
    h.sign_in(&mut browser, operator(), None).await;
    let token = csrf_token_of(&browser.get(&h.app, SHELL).await.body);

    browser
        .post_form(
            &h.app,
            &cancel_path(),
            Some(PUBLIC_URL),
            &[("csrf_token", &token), ("reason", REASON)],
        )
        .await;

    drop(guard);
    let log = h.log.text();
    let line = log
        .lines()
        .find(|line| line.contains("action=call.cancelled"))
        .unwrap_or_else(|| panic!("{log}"));
    for expected in ["surface=ui ", "subject=ann ", "outcome=accepted "] {
        assert!(line.contains(expected), "{expected}: {line}");
    }
}

#[tokio::test]
async fn a_viewers_cancel_is_refused_audited_and_never_reaches_the_write() {
    let (scripted, commands) = cancelling(|| Ok(Some(cancelled())));
    let h = harness_over(scripted.reads, scripted.writes).await;
    let guard = h.log.guard();
    let mut browser = Browser::default();
    h.sign_in(&mut browser, viewer(), None).await;
    let token = csrf_token_of(&browser.get(&h.app, SHELL).await.body);

    let reply = browser
        .post_form(
            &h.app,
            &cancel_path(),
            Some(PUBLIC_URL),
            &[("csrf_token", &token), ("reason", REASON)],
        )
        .await;

    drop(guard);
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert!(
        reply
            .body
            .contains("needs the <strong>operator</strong> role"),
        "{}",
        reply.body
    );
    assert_eq!(commands.received().len(), 0);
    let log = h.log.text();
    let line = log
        .lines()
        .find(|line| line.contains("action=control.denied"))
        .unwrap_or_else(|| panic!("{log}"));
    assert!(
        line.contains("surface=ui ") && line.contains("subject=vic "),
        "{line}"
    );
}

#[tokio::test]
async fn a_cancel_without_the_token_or_from_another_origin_is_refused_before_anything_is_asked() {
    let (scripted, commands) = cancelling(|| Ok(Some(cancelled())));
    let h = harness_over(scripted.reads, scripted.writes).await;
    let _log = h.log.guard();
    let mut browser = Browser::default();
    h.sign_in(&mut browser, operator(), None).await;
    let token = csrf_token_of(&browser.get(&h.app, SHELL).await.body);

    let no_token = browser
        .post_form(
            &h.app,
            &cancel_path(),
            Some(PUBLIC_URL),
            &[("reason", REASON)],
        )
        .await;
    let foreign = browser
        .post_form(
            &h.app,
            &cancel_path(),
            Some("https://evil.example"),
            &[("csrf_token", &token), ("reason", REASON)],
        )
        .await;

    assert_eq!(no_token.status, StatusCode::FORBIDDEN);
    assert_eq!(foreign.status, StatusCode::FORBIDDEN);
    assert_eq!(commands.received().len(), 0);
}

#[tokio::test]
async fn a_cancel_the_admin_api_refuses_is_shown_with_its_problem() {
    let (scripted, _commands) = cancelling(|| Ok(Some(cancelled())));

    let (_h, reply) = post(
        scripted,
        operator(),
        SHELL,
        &cancel_path(),
        &[("reason", "")],
    )
    .await;

    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    assert!(reply.body.contains("callout-bad"), "{}", reply.body);
    assert!(reply.body.contains("reason"), "{}", reply.body);
}

#[tokio::test]
async fn a_call_nobody_holds_is_a_not_found_shown_in_place() {
    let (scripted, _commands) = cancelling(|| Ok(None));

    let (_h, reply) = post(
        scripted,
        operator(),
        SHELL,
        &cancel_path(),
        &[("reason", REASON)],
    )
    .await;

    assert_eq!(reply.status, StatusCode::NOT_FOUND);
    assert!(reply.body.contains("no call has this id"), "{}", reply.body);
}

#[tokio::test]
async fn an_unconfirmed_cancel_is_shown_as_such_with_the_advice_to_read_the_state_before_repeating()
{
    let (scripted, _commands) = cancelling(|| {
        Err(WriteError::Unconfirmed(
            "the Backend did not confirm".to_owned(),
        ))
    });

    let (_h, reply) = post(
        scripted,
        operator(),
        SHELL,
        &cancel_path(),
        &[("reason", REASON)],
    )
    .await;

    assert_eq!(reply.status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(reply.body.contains("callout-warn"), "{}", reply.body);
    assert!(
        reply.body.contains("may or may not have been applied"),
        "{}",
        reply.body
    );
    assert!(
        reply
            .body
            .contains("Do not repeat it before reading the state"),
        "{}",
        reply.body
    );
    assert!(
        reply.body.contains(&format!("href=\"/ui/calls/{CALL}\"")),
        "{}",
        reply.body
    );
}

#[tokio::test]
async fn a_call_page_shows_the_cancel_to_an_operator_and_disabled_with_the_role_it_needs_to_a_viewer()
 {
    let running = {
        let mut record = call_detail_test::record();
        record.state = CallState::Running;
        record.outcome = None;
        record
    };
    for (claims, enabled) in [(operator(), true), (viewer(), false)] {
        let record = running.clone();
        let reads = AdminReads {
            call: scripted_read(move || Ok(Some(record.clone()))).0,
            ..quiet_reads()
        };
        let h = harness_over(reads, unreachable_writes()).await;
        let mut browser = Browser::default();
        h.sign_in(&mut browser, claims, None).await;

        let page = browser.get(&h.app, &format!("/ui/calls/{CALL}")).await;

        assert!(page.body.contains("Cancel call…"), "{}", page.body);
        assert_eq!(
            page.body.contains(
                "class=\"btn btn-danger\" command=\"show-modal\" commandfor=\"dlg-cancel\" disabled"
            ),
            !enabled,
            "{}",
            page.body
        );
        assert_eq!(
            page.body.contains("Needs the operator role"),
            !enabled,
            "{}",
            page.body
        );
    }
}

#[tokio::test]
async fn the_confirmation_names_what_it_will_do() {
    let mut record = call_detail_test::record();
    record.state = CallState::Running;
    record.outcome = None;
    let reads = AdminReads {
        call: scripted_read(move || Ok(Some(record.clone()))).0,
        ..quiet_reads()
    };
    let h = harness_over(reads, unreachable_writes()).await;
    let mut browser = Browser::default();
    h.sign_in(&mut browser, operator(), None).await;

    let page = browser.get(&h.app, &format!("/ui/calls/{CALL}")).await;

    assert!(
        page.body.contains("<dialog id=\"dlg-cancel\""),
        "{}",
        page.body
    );
    assert!(
        page.body.contains(&format!("Cancel call {CALL}?")),
        "{}",
        page.body
    );
    assert!(page.body.contains("name=\"reason\""), "{}", page.body);
    assert!(
        page.body.contains("hx-target=\"#action-result\""),
        "{}",
        page.body
    );
}

#[tokio::test]
async fn a_bulk_cancel_reaches_the_write_with_the_filter_and_shows_the_count_and_offers_a_repeat_when_more_remain()
 {
    let (cancel_matching, commands) = scripted_write(|| {
        Ok(BulkCancelled {
            cancelled: 500,
            more: true,
            failure: None,
        })
    });
    let scripted = Scripted {
        reads: quiet_reads(),
        writes: AdminWrites {
            cancel_matching,
            ..unreachable_writes()
        },
    };
    let (_h, reply) = post(
        scripted,
        operator(),
        SHELL,
        "/ui/calls/cancel",
        &[
            ("op", "acme.orders.v1.Orders/Create"),
            ("state", "QUEUED"),
            ("reason", REASON),
        ],
    )
    .await;
    let asked: Vec<(CallFilter, String, CancelReason, BulkProgress)> = commands.received();
    assert_eq!(asked.len(), 1);
    assert_eq!(
        asked[0].0.op,
        Some("acme.orders.v1.Orders/Create".parse().unwrap())
    );
    assert_eq!(asked[0].1, "control:ann");

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert!(reply.body.contains("500 calls cancelled"), "{}", reply.body);
    assert!(reply.body.contains("More calls match"), "{}", reply.body);
    assert!(reply.body.contains("Repeat"), "{}", reply.body);
    assert!(
        reply.body.contains("name=\"reason\""),
        "the repeat carries the filter and the reason again: {}",
        reply.body
    );
}

#[tokio::test]
async fn a_bulk_cancel_without_a_filter_is_the_problem_the_admin_api_gives() {
    let (cancel_matching, _commands) = scripted_write(|| {
        Ok(BulkCancelled {
            cancelled: 0,
            more: false,
            failure: None,
        })
    });
    let scripted = Scripted {
        reads: quiet_reads(),
        writes: AdminWrites {
            cancel_matching,
            ..unreachable_writes()
        },
    };

    let (_h, reply) = post(
        scripted,
        operator(),
        SHELL,
        "/ui/calls/cancel",
        &[("reason", REASON)],
    )
    .await;

    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    assert!(reply.body.contains("names none of"), "{}", reply.body);
}

#[tokio::test]
async fn a_viewer_may_not_cancel_in_bulk() {
    let (cancel_matching, commands) = scripted_write(|| {
        Ok(BulkCancelled {
            cancelled: 1,
            more: false,
            failure: None,
        })
    });
    let scripted = Scripted {
        reads: quiet_reads(),
        writes: AdminWrites {
            cancel_matching,
            ..unreachable_writes()
        },
    };

    let (_h, reply) = post(
        scripted,
        viewer(),
        SHELL,
        "/ui/calls/cancel",
        &[("op", "acme.orders.v1.Orders/Create"), ("reason", REASON)],
    )
    .await;

    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert_eq!(commands.received().len(), 0);
}

#[tokio::test]
async fn an_operator_removes_a_registration_and_sees_what_was_removed() {
    let (remove_registration, commands) = scripted_write(|| {
        Ok(Some(RemovedRegistration {
            reg_id: REG.parse::<RegId>().unwrap(),
            client_id: "orders-app".to_owned(),
            group: "blue".to_owned(),
            ops: vec!["acme.orders.v1.Orders/Create".to_owned()],
        }))
    });
    let scripted = Scripted {
        reads: quiet_reads(),
        writes: AdminWrites {
            remove_registration,
            ..unreachable_writes()
        },
    };

    let (_h, reply) = post(
        scripted,
        operator(),
        SHELL,
        &format!("/ui/registrations/{REG}/remove"),
        &[],
    )
    .await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(commands.received(), vec![REG.parse::<RegId>().unwrap()]);
    assert!(
        reply.body.contains("orders-app") && reply.body.contains("blue"),
        "{}",
        reply.body
    );
    assert!(
        reply.body.contains("may register again"),
        "a removal bars nothing, and the page says so: {}",
        reply.body
    );
}

#[tokio::test]
async fn an_admin_deletes_a_contract_and_an_operator_may_not() {
    for (claims, allowed) in [(admin(), true), (operator(), false)] {
        let (delete_contract, commands) = scripted_write(|| {
            Ok(ContractDeletion::Deleted {
                revision: 3,
                made: true,
            })
        });
        let scripted = Scripted {
            reads: quiet_reads(),
            writes: AdminWrites {
                delete_contract,
                ..unreachable_writes()
            },
        };

        let (_h, reply) = post(
            scripted,
            claims,
            SHELL,
            "/ui/contracts/acme.orders.v1/delete",
            &[],
        )
        .await;

        assert_eq!(
            reply.status,
            if allowed {
                StatusCode::OK
            } else {
                StatusCode::FORBIDDEN
            }
        );
        assert_eq!(
            commands.received(),
            if allowed {
                vec!["acme.orders.v1".parse::<ContractPackage>().unwrap()]
            } else {
                Vec::new()
            }
        );
        if allowed {
            assert!(
                reply.body.contains("acme.orders.v1") && reply.body.contains("deleted"),
                "{}",
                reply.body
            );
        }
    }
}

#[tokio::test]
async fn a_contract_deletion_refused_for_ops_in_use_names_them() {
    let (delete_contract, _commands) = scripted_write(|| {
        Ok(ContractDeletion::InUse(vec![
            "acme.orders.v1.Orders/Create".to_owned(),
            "acme.orders.v1.Orders/Ship".to_owned(),
        ]))
    });
    let scripted = Scripted {
        reads: quiet_reads(),
        writes: AdminWrites {
            delete_contract,
            ..unreachable_writes()
        },
    };

    let (_h, reply) = post(
        scripted,
        admin(),
        SHELL,
        "/ui/contracts/acme.orders.v1/delete",
        &[],
    )
    .await;

    assert_eq!(reply.status, StatusCode::CONFLICT);
    assert!(reply.body.contains("callout-bad"), "{}", reply.body);
    assert!(
        reply.body.contains("acme.orders.v1.Orders/Create")
            && reply.body.contains("acme.orders.v1.Orders/Ship"),
        "{}",
        reply.body
    );
}

type Asked = (
    CallId,
    PayloadPart,
    Option<String>,
    ostrel_core::inspection::Clearance,
);

fn revealing(
    answer: impl Fn() -> Result<Result<Inspected, InspectionRefused>, ReadError> + Send + Sync + 'static,
) -> (Scripted, Queries<Asked>) {
    let (payload, asked) = scripted_read(answer);
    (
        Scripted {
            reads: AdminReads {
                payload,
                ..quiet_reads()
            },
            writes: unreachable_writes(),
        },
        asked,
    )
}

fn reveal_path() -> String {
    format!("/ui/calls/{CALL}/payload")
}

#[tokio::test]
async fn an_admin_reveals_a_payload_only_by_the_reveal_action_and_the_answer_is_never_cached() {
    let (scripted, asked) = revealing(|| {
        Ok(Ok(payload_test::shown(
            PayloadPart::Result,
            None,
            &json!({"invoice": "inv-1"}),
        )))
    });

    let (_h, reply) = post(
        scripted,
        admin(),
        SHELL,
        &reveal_path(),
        &[("part", "result")],
    )
    .await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert!(reply.body.contains("inv-1"), "{}", reply.body);
    assert_eq!(reply.header("cache-control"), Some("no-store"));
    assert_eq!(asked.received().len(), 1);
}

#[tokio::test]
async fn a_call_page_reads_no_payload_until_the_reveal_button_is_pressed() {
    let (payload, asked) = scripted_read(
        || -> Result<Result<Inspected, InspectionRefused>, ReadError> {
            panic!("a page reads no payload")
        },
    );
    let mut record = call_detail_test::record();
    record.collect = None;
    let reads = AdminReads {
        call: scripted_read(move || Ok(Some(record.clone()))).0,
        payload,
        ..quiet_reads()
    };
    let h = harness_over(reads, unreachable_writes()).await;
    let mut browser = Browser::default();
    h.sign_in(&mut browser, admin(), None).await;

    let page = browser.get(&h.app, &format!("/ui/calls/{CALL}")).await;

    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(page.body.contains("Reveal result"), "{}", page.body);
    assert!(
        page.body
            .contains(&format!("hx-post=\"/ui/calls/{CALL}/payload\"")),
        "{}",
        page.body
    );
    assert_eq!(asked.received().len(), 0);
}

#[tokio::test]
async fn a_reveal_refused_for_an_op_that_is_not_inspectable_is_shown_with_the_reason_and_the_refusal_is_the_admin_apis()
 {
    let (scripted, _asked) = revealing(|| {
        Ok(Err(InspectionRefused::NotInspectable {
            op: "acme.orders.v1.Orders/Create".parse().unwrap(),
        }))
    });

    let (_h, reply) = post(
        scripted,
        admin(),
        SHELL,
        &reveal_path(),
        &[("part", "result")],
    )
    .await;

    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert!(reply.body.contains("callout-bad"), "{}", reply.body);
    assert!(reply.body.contains("inspectable"), "{}", reply.body);
}

#[tokio::test]
async fn the_request_of_a_terminal_call_is_gone_and_the_page_says_so() {
    let (scripted, _asked) = revealing(|| Ok(Err(InspectionRefused::RequestGone)));

    let (_h, reply) = post(
        scripted,
        admin(),
        SHELL,
        &reveal_path(),
        &[("part", "request")],
    )
    .await;

    assert_eq!(reply.status, StatusCode::CONFLICT);
    assert!(reply.body.contains("callout-bad"), "{}", reply.body);
}

#[tokio::test]
async fn an_operator_may_not_reveal_and_a_part_that_is_neither_request_nor_result_is_refused() {
    let (scripted, asked) = revealing(|| {
        Ok(Ok(payload_test::shown(
            PayloadPart::Result,
            None,
            &json!({}),
        )))
    });
    let (_h, operators) = post(
        scripted,
        operator(),
        SHELL,
        &reveal_path(),
        &[("part", "result")],
    )
    .await;
    let (scripted, asked_bad) = revealing(|| {
        Ok(Ok(payload_test::shown(
            PayloadPart::Result,
            None,
            &json!({}),
        )))
    });
    let (_h2, bad_part) = post(
        scripted,
        admin(),
        SHELL,
        &reveal_path(),
        &[("part", "token")],
    )
    .await;

    assert_eq!(
        asked.received().len(),
        0,
        "an operator's reveal is refused before any payload is read"
    );
    assert_eq!(operators.status, StatusCode::FORBIDDEN);
    assert_eq!(bad_part.status, StatusCode::BAD_REQUEST);
    assert_eq!(asked_bad.received().len(), 0);
}

#[tokio::test]
async fn a_contract_check_is_made_for_a_viewer_and_its_answer_is_shown_in_place_and_not_kept() {
    use ostrel_registry::pipeline::CheckReport;
    let (check, calls) = crate::admin_api::test_support::scripted_check(|| {
        Ok(CheckReport {
            content_hash: crate::admin_api::test_support::content_hash(),
            previous: None,
            warnings: Vec::new(),
            removed_ops: Vec::new(),
            forced_changes: Vec::new(),
        })
    });
    let h = harness_with_check(check).await;
    let mut browser = Browser::default();
    h.sign_in(&mut browser, viewer(), None).await;
    let token = csrf_token_of(&browser.get(&h.app, SHELL).await.body);
    let boundary = "XBOUNDARYX";
    let body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"package\"\r\n\r\nacme.orders.v1\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"descriptor_set\"; filename=\"d.bin\"\r\nContent-Type: application/octet-stream\r\n\r\nDESCRIPTOR\r\n--{boundary}--\r\n"
    );

    let reply = browser
        .send_raw_body(
            &h.app,
            Method::POST,
            "/ui/contracts/check",
            Some(PUBLIC_URL),
            (
                &format!("multipart/form-data; boundary={boundary}"),
                body.into_bytes(),
            ),
            &[("x-csrf-token", &token)],
        )
        .await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert!(reply.body.contains("Checked"), "{}", reply.body);
    assert!(reply.body.contains("first revision"), "{}", reply.body);
    assert!(reply.body.contains("sha256:"), "{}", reply.body);
    let received = calls.calls();
    assert_eq!(received.len(), 1);
    assert_eq!(received[0].1.package, "acme.orders.v1");
    assert_eq!(received[0].1.descriptor_set.as_ref(), b"DESCRIPTOR");
}
