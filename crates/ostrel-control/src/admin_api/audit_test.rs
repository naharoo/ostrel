use std::sync::Arc;

use ostrel_core::audit::AuditClock;
use ostrel_gateway_proto::identifiers::Ts;

use super::*;
use crate::admin_api::test_support::CapturedLog;

const AT: i64 = 1_800_000_000_000_000;

fn actor() -> Actor {
    Actor {
        subject: "ann".to_owned(),
        ip: Some("10.0.0.1".to_owned()),
    }
}

fn audit_log() -> AuditLog {
    let now: AuditClock = Arc::new(|| Ts::try_from(AT).unwrap());
    AuditLog::log_only(now)
}

/// The log text with the random id of its record taken out.
fn without_id(text: &str) -> String {
    let (before, after) = text.split_once(" id=").unwrap();
    let (_id, rest) = after.split_once(' ').unwrap();
    format!("{before}{rest}")
}

#[tokio::test]
async fn a_push_is_audited_with_its_actor_its_target_and_its_outcome() {
    let log = CapturedLog::default();
    let actor = actor();

    {
        let _guard = log.guard();
        record_push(
            &audit_log(),
            &actor,
            "acme.orders.v1",
            "compatible with revision 2",
        )
        .await;
    }

    assert_eq!(
        without_id(&log.text()),
        format!(
            " INFO ostrel::audit: ts={AT} surface=admin_api subject=ann client_id= ip=10.0.0.1 \
             action=contract.pushed target=acme.orders.v1 outcome=accepted trace_id= span_id= \
             details=detail=compatible with revision 2\n"
        )
    );
}

#[tokio::test]
async fn a_forced_push_is_audited_as_forced() {
    let log = CapturedLog::default();
    let actor = actor();

    {
        let _guard = log.guard();
        record_forced_push(
            &audit_log(),
            &actor,
            "acme.orders.v1",
            "forced over 1 breaking change from revision 2",
        )
        .await;
    }

    assert_eq!(
        without_id(&log.text()),
        format!(
            " INFO ostrel::audit: ts={AT} surface=admin_api subject=ann client_id= ip=10.0.0.1 \
             action=contract.pushed_forced target=acme.orders.v1 outcome=accepted trace_id= span_id= \
             details=detail=forced over 1 breaking change from revision 2\n"
        )
    );
}

#[tokio::test]
async fn an_ownership_denial_is_audited_as_denied() {
    let log = CapturedLog::default();
    let actor = actor();

    {
        let _guard = log.guard();
        record_ownership_denied(
            &audit_log(),
            &actor,
            "acme.orders.v1",
            "the registry.ownership rule of prefix `acme.` does not allow pushing acme.orders.v1",
        )
        .await;
    }

    assert_eq!(
        without_id(&log.text()),
        format!(
            " INFO ostrel::audit: ts={AT} surface=admin_api subject=ann client_id= ip=10.0.0.1 \
             action=contract.ownership_denied target=acme.orders.v1 outcome=denied trace_id= span_id= \
             details=detail=the registry.ownership rule of prefix `acme.` does not allow pushing acme.orders.v1\n"
        )
    );
}

#[tokio::test]
async fn a_refused_role_is_audited_as_a_control_denial() {
    let log = CapturedLog::default();
    let actor = actor();

    {
        let _guard = log.guard();
        record_control_denied(
            &audit_log(),
            &actor,
            "the bearer token grants no control role",
        )
        .await;
    }

    assert_eq!(
        without_id(&log.text()),
        format!(
            " INFO ostrel::audit: ts={AT} surface=admin_api subject=ann client_id= ip=10.0.0.1 \
             action=control.denied target= outcome=denied trace_id= span_id= \
             details=detail=the bearer token grants no control role\n"
        )
    );
}

#[tokio::test]
async fn a_peer_with_no_address_is_audited_with_an_empty_ip() {
    let log = CapturedLog::default();

    {
        let _guard = log.guard();
        record_control_denied(&audit_log(), &Actor::unauthenticated(None), "no token").await;
    }

    assert_eq!(
        without_id(&log.text()),
        format!(
            " INFO ostrel::audit: ts={AT} surface=admin_api subject= client_id= ip= \
             action=control.denied target= outcome=denied trace_id= span_id= details=detail=no token\n"
        )
    );
}
