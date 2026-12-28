use ostrel_backend::types::{
    ClaimId, DispatchedClaim, GatedDispatch, LocalClaim, NewCall, NotClaimed, Registration,
};
use ostrel_gateway_proto::identifiers::{GroupName, OpId};

use super::*;
use crate::state::test_support::{
    claim_request, create, dispatch_to, group, new_call, registration, ts, with_group_limit,
};

fn queue(state: &mut State, limit: Option<u32>) -> NewCall {
    let call = new_call(&create(), ts(5_000));
    let call = match limit {
        Some(limit) => with_group_limit(call, limit),
        None => call,
    };
    state.admit(call.clone(), ts(0)).unwrap();
    state
        .dispatch(&call.call_id, &dispatch_to("default", ts(3_000)), ts(0))
        .unwrap();
    call
}

fn registered(state: &mut State) -> Registration {
    let r = registration("s1", "default", &[create()]);
    state.membership.register(r.clone(), ts(0)).unwrap();
    r
}

fn elsewhere(running: u32) -> GroupRoom {
    GroupRoom::default().with_running_elsewhere(create(), group("default"), running)
}

fn wanted() -> Vec<(OpId, GroupName)> {
    vec![(create(), group("default"))]
}

#[test]
fn a_claim_that_meets_a_limited_candidate_without_room_takes_nothing_and_names_its_op() {
    let mut state = State::default();
    let r = registered(&mut state);
    queue(&mut state, Some(1));

    let asked = state
        .claim_gated(
            claim_request(&r, "claim-1", 5),
            Some(&GroupRoom::default()),
            ts(40),
        )
        .unwrap();

    assert_eq!(
        (asked.claimed.invocations.len(), asked.wanting),
        (0, wanted())
    );
    let given = state
        .claim_gated(claim_request(&r, "claim-1", 5), Some(&elsewhere(0)), ts(41))
        .unwrap();
    assert_eq!(
        (given.claimed.invocations.len(), given.wanting),
        (1, Vec::new()),
        "the refusal left the candidate queued and the claim id unremembered"
    );
}

#[test]
fn the_attempts_running_elsewhere_count_against_the_limit() {
    let mut state = State::default();
    let r = registered(&mut state);
    queue(&mut state, Some(2));

    let full = state
        .claim_gated(claim_request(&r, "claim-1", 5), Some(&elsewhere(2)), ts(40))
        .unwrap();
    let one_left = state
        .claim_gated(claim_request(&r, "claim-2", 5), Some(&elsewhere(1)), ts(41))
        .unwrap();

    assert_eq!(
        (full.claimed.invocations.len(), full.wanting),
        (0, Vec::new())
    );
    assert_eq!(one_left.claimed.invocations.len(), 1);
}

#[test]
fn a_room_with_no_place_left_is_not_a_reason_to_ask_again() {
    let mut state = State::default();
    let r = registered(&mut state);
    queue(&mut state, Some(1));

    let none = state
        .claim_gated(
            claim_request(&r, "claim-1", 5),
            Some(&elsewhere(u32::MAX)),
            ts(40),
        )
        .unwrap();

    assert_eq!(
        (none.claimed.invocations.len(), none.wanting),
        (0, Vec::new())
    );
}

#[test]
fn a_claim_of_calls_without_a_group_limit_never_asks_for_room() {
    let mut state = State::default();
    let r = registered(&mut state);
    queue(&mut state, None);

    let answer = state
        .claim_gated(
            claim_request(&r, "claim-1", 5),
            Some(&GroupRoom::default()),
            ts(40),
        )
        .unwrap();

    assert_eq!(
        (answer.claimed.invocations.len(), answer.wanting),
        (1, Vec::new())
    );
}

#[test]
fn a_limited_candidate_beyond_what_the_claim_would_take_is_not_asked_about() {
    let mut state = State::default();
    let r = registered(&mut state);
    queue(&mut state, None);
    queue(&mut state, Some(1));

    let one = state
        .claim_gated(
            claim_request(&r, "claim-1", 1),
            Some(&GroupRoom::default()),
            ts(40),
        )
        .unwrap();
    let two = state
        .claim_gated(
            claim_request(&r, "claim-2", 2),
            Some(&GroupRoom::default()),
            ts(41),
        )
        .unwrap();

    assert_eq!(
        (one.claimed.invocations.len(), one.wanting),
        (1, Vec::new())
    );
    assert_eq!((two.claimed.invocations.len(), two.wanting), (0, wanted()));
}

#[test]
fn a_dispatch_and_claim_of_a_limited_call_without_room_writes_nothing_and_names_its_op() {
    let mut state = State::default();
    let r = registered(&mut state);
    let call = new_call(&create(), ts(5_000));
    let call = with_group_limit(call, 1);
    state.admit(call.clone(), ts(0)).unwrap();
    let claim = LocalClaim {
        claim_id: ClaimId::try_from("claim-1").unwrap(),
        reg_id: r.reg_id,
        session_id: r.session_id.clone(),
        node_id: r.node_id,
        lease_ttl: crate::state::test_support::LEASE_TTL,
    };
    let spec = dispatch_to("default", ts(3_000));

    let asked = state
        .dispatch_and_claim_gated(
            &call.call_id,
            &spec,
            &claim,
            None,
            Some(&GroupRoom::default()),
            ts(40),
        )
        .unwrap();
    let given = state
        .dispatch_and_claim_gated(
            &call.call_id,
            &spec,
            &claim,
            None,
            Some(&elsewhere(0)),
            ts(41),
        )
        .unwrap();

    assert_eq!(
        asked,
        GatedDispatch::Wanting {
            op: create(),
            group: group("default")
        }
    );
    assert!(matches!(
        given,
        GatedDispatch::Answered(answer) if matches!(*answer, DispatchedClaim::Claimed { .. })
    ));
}

#[test]
fn a_dispatch_and_claim_with_the_limit_reached_elsewhere_only_dispatches() {
    let mut state = State::default();
    let r = registered(&mut state);
    let call = with_group_limit(new_call(&create(), ts(5_000)), 1);
    state.admit(call.clone(), ts(0)).unwrap();
    let claim = LocalClaim {
        claim_id: ClaimId::try_from("claim-1").unwrap(),
        reg_id: r.reg_id,
        session_id: r.session_id.clone(),
        node_id: r.node_id,
        lease_ttl: crate::state::test_support::LEASE_TTL,
    };

    let answer = state
        .dispatch_and_claim_gated(
            &call.call_id,
            &dispatch_to("default", ts(3_000)),
            &claim,
            None,
            Some(&elsewhere(1)),
            ts(40),
        )
        .unwrap();

    assert!(matches!(
        answer,
        GatedDispatch::Answered(answer) if matches!(
            *answer,
            DispatchedClaim::Dispatched { because: NotClaimed::GroupAtLimit, .. }
        )
    ));
}
