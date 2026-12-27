use ostrel_backend::types::{
    ClaimId, DispatchedClaim, LocalClaim, NewCall, NotClaimed, Registration,
};
use ostrel_gateway_proto::identifiers::AttemptRef;
use ostrel_values::Ts;

use super::*;
use crate::state::test_support::{
    attempt, create, dispatch_to, new_call, roomy_registration, run_many, ts, with_group_limit,
};

fn blue() -> OpId {
    crate::state::test_support::op("acme.orders.v1.Orders/Amend")
}

fn local_claim(r: &Registration, claim_id: &str) -> LocalClaim {
    LocalClaim {
        claim_id: ClaimId::try_from(claim_id).unwrap(),
        reg_id: r.reg_id,
        session_id: r.session_id.clone(),
        node_id: r.node_id,
        lease_ttl: crate::state::test_support::LEASE_TTL,
    }
}

struct Busy {
    state: State,
    registration: Registration,
    create_in_default: Vec<AttemptRef>,
}

/// Five attempts of `create` and three of `blue` run in `default`, two of `create` run in `green`, none limited.
fn busy() -> Busy {
    let mut state = State::default();
    let registration = roomy_registration("default", &[create(), blue()]);
    state
        .membership
        .register(registration.clone(), ts(0))
        .unwrap();
    let green = roomy_registration("green", &[create()]);
    state.membership.register(green.clone(), ts(0)).unwrap();
    let create_in_default = run_many(&mut state, &registration, &create(), 5);
    run_many(&mut state, &registration, &blue(), 3);
    run_many(&mut state, &green, &create(), 2);
    state.calls.take_group_place_checks();
    Busy {
        state,
        registration,
        create_in_default,
    }
}

fn step(busy: &mut Busy, call: &NewCall, claim_id: &str) -> DispatchedClaim {
    let now: Ts = ts(40);
    busy.state.admit(call.clone(), now).unwrap();
    busy.state
        .dispatch_and_claim(
            &call.call_id,
            &dispatch_to("default", ts(3_000)),
            &local_claim(&busy.registration, claim_id),
            now,
        )
        .unwrap()
}

#[test]
fn a_step_for_a_call_without_a_group_limit_checks_no_attempt_of_any_group_set() {
    let mut busy = busy();
    let call = new_call(&create(), ts(5_000));

    let outcome = step(&mut busy, &call, "step-unlimited");

    let DispatchedClaim::Claimed { invocation, .. } = outcome else {
        panic!("the step claims the call: {outcome:?}");
    };
    assert_eq!(invocation.attempt_ref, attempt(call.call_id, 1));
    assert_eq!(
        busy.state.calls.take_group_place_checks(),
        Vec::new(),
        "no limit asks for the count, so no running attempt is looked up"
    );
}

#[test]
fn a_step_for_a_call_with_a_group_limit_checks_the_attempts_of_its_op_and_group_only() {
    let mut busy = busy();
    let call = with_group_limit(new_call(&create(), ts(5_000)), 10);

    let outcome = step(&mut busy, &call, "step-limited");

    assert!(
        matches!(outcome, DispatchedClaim::Claimed { .. }),
        "{outcome:?}"
    );
    let checked: std::collections::HashSet<AttemptRef> = busy
        .state
        .calls
        .take_group_place_checks()
        .into_iter()
        .collect();
    assert_eq!(
        checked,
        busy.create_in_default.iter().cloned().collect(),
        "exactly the five attempts of the op in the claimer's group are looked up"
    );
}

#[test]
fn a_step_for_a_call_whose_group_is_at_its_limit_only_dispatches_it() {
    let mut busy = busy();
    let call = with_group_limit(new_call(&create(), ts(5_000)), 5);

    let outcome = step(&mut busy, &call, "step-at-limit");

    assert!(
        matches!(
            outcome,
            DispatchedClaim::Dispatched {
                because: NotClaimed::GroupAtLimit,
                ..
            }
        ),
        "{outcome:?}"
    );
}
