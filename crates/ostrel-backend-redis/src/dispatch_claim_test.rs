use std::num::NonZeroU64;
use std::time::Duration;

use ostrel_backend::types::{ClaimId, SessionId, SpanId, Target};
use ostrel_gateway_proto::identifiers::{AttemptNumber, Branch};

use super::*;
use crate::test_support::ts;

const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";
const REG: &str = "r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";
const NODE: &str = "n_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";

fn call_id() -> CallId {
    CALL.parse().unwrap()
}

fn text(value: &str) -> Value {
    Value::BulkString(value.as_bytes().to_vec())
}

fn to_default() -> DispatchSpec {
    DispatchSpec {
        prefer: None,
        target: Target::Group {
            span_id: SpanId::from_nonzero(NonZeroU64::MIN),
            branch: Branch::Unicast,
            group: "default".parse().unwrap(),
        },
        attempt: AttemptNumber::try_from(1).unwrap(),
        queue_expires_at: ts(9_000),
        avoid_session: None,
        collect: None,
    }
}

fn claim() -> LocalClaim {
    LocalClaim {
        claim_id: ClaimId::try_from("claim-1").unwrap(),
        reg_id: REG.parse().unwrap(),
        session_id: SessionId::try_from("s1").unwrap(),
        node_id: NODE.parse().unwrap(),
        lease_ttl: Duration::from_secs(30),
    }
}

#[test]
fn the_step_sends_the_dispatch_of_one_group_then_the_claim_then_no_credit_decision_and_no_room() {
    let spec = to_default();
    let claim = claim();
    let step = DispatchClaiming::new(call_id(), &spec, &claim).unwrap();

    assert_eq!(
        step.args(),
        Dispatching::new(call_id(), &spec)
            .unwrap()
            .args()
            .text("claim-1")
            .text(REG)
            .text("s1")
            .text(NODE)
            .text(30_000_000)
            .text(ostrel_backend::CLAIM_REPLAY_WINDOW.as_micros())
            .text(ostrel_backend::CLAIM_PASS_BOUND)
            .text("")
            .text(0)
    );
}

#[test]
fn a_target_that_is_not_the_queue_of_one_group_of_a_unicast_call_is_invalid() {
    let claim = claim();
    let unassigned = DispatchSpec {
        target: Target::Unassigned {
            allowed_groups: None,
            span_id: SpanId::from_nonzero(NonZeroU64::MIN),
        },
        ..to_default()
    };
    let branch = DispatchSpec {
        target: Target::Group {
            span_id: SpanId::from_nonzero(NonZeroU64::MIN),
            branch: Branch::Group("default".parse().unwrap()),
            group: "default".parse().unwrap(),
        },
        ..to_default()
    };

    for spec in [unassigned, branch] {
        let BackendError::Invalid { detail } =
            DispatchClaiming::new(call_id(), &spec, &claim).unwrap_err()
        else {
            panic!("expected an invalid step for {spec:?}");
        };
        assert_eq!(
            detail,
            DispatchClaimError::NotAUnicastGroup { call_id: call_id() }.to_string()
        );
    }
}

#[test]
fn a_lease_of_no_time_is_invalid() {
    let spec = to_default();
    let claim = LocalClaim {
        lease_ttl: Duration::ZERO,
        ..claim()
    };

    assert!(matches!(
        DispatchClaiming::new(call_id(), &spec, &claim),
        Err(BackendError::Invalid { .. })
    ));
}

fn reply(fields: Vec<Value>) -> Value {
    Value::Array(fields)
}

#[test]
fn every_reason_the_script_names_is_the_reason_the_step_reports() {
    let spec = to_default();
    let claim = claim();
    let step = DispatchClaiming::new(call_id(), &spec, &claim).unwrap();
    let reasons = [
        ("call_not_admitted", NotClaimed::CallNotAdmitted),
        ("registration_not_live", NotClaimed::RegistrationNotLive),
        ("no_credits", NotClaimed::NoCredits),
        ("group_at_limit", NotClaimed::GroupAtLimit),
        ("queue_expired", NotClaimed::QueueExpired),
        (
            "kept_from_the_registration",
            NotClaimed::KeptFromTheRegistration,
        ),
        ("older_invocation_waits", NotClaimed::OlderInvocationWaits),
    ];

    for (tag, because) in reasons {
        assert_eq!(
            step.outcome(reply(vec![text("dispatched"), text(tag), text("stale")]))
                .unwrap(),
            DispatchedClaim::Dispatched {
                transition: Transition::Stale,
                because
            },
            "{tag}"
        );
    }
}

#[test]
fn a_reason_the_script_does_not_name_is_unexpected() {
    let spec = to_default();
    let claim = claim();
    let step = DispatchClaiming::new(call_id(), &spec, &claim).unwrap();

    let error = step
        .outcome(reply(vec![
            text("dispatched"),
            text("tired"),
            text("stale"),
        ]))
        .unwrap_err();

    assert!(matches!(error, BackendError::Internal { .. }), "{error:?}");
}

#[test]
fn a_claim_id_that_was_made_as_another_claim_is_a_conflict_and_a_refusal_is_invalid() {
    let spec = to_default();
    let claim = claim();
    let step = DispatchClaiming::new(call_id(), &spec, &claim).unwrap();

    assert!(matches!(
        step.outcome(reply(vec![text("reused")])),
        Err(BackendError::Conflict { .. })
    ));
    let BackendError::Invalid { detail } = step
        .outcome(reply(vec![text("invalid"), text("because")]))
        .unwrap_err()
    else {
        panic!("expected an invalid step");
    };
    assert_eq!(detail, "because");
}
