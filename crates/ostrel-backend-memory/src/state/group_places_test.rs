use ostrel_gateway_proto::identifiers::{AttemptNumber, Branch, CallId};

use super::*;

fn op(name: &str) -> OpId {
    format!("acme.orders.v1.Orders/{name}").parse().unwrap()
}

fn group(name: &str) -> GroupName {
    GroupName::try_from(name).unwrap()
}

fn attempt() -> AttemptRef {
    AttemptRef {
        call_id: CallId::generate(),
        branch: Branch::Unicast,
        attempt: AttemptNumber::FIRST,
    }
}

fn always(_: &AttemptRef) -> bool {
    true
}

#[test]
fn an_attempt_that_entered_counts_in_its_op_and_group_only() {
    let mut places = GroupPlacesState::default();
    let running = attempt();
    places.enter(op("Place"), group("blue"), running);

    assert_eq!(places.running(&op("Place"), &group("blue"), always), 1);
    assert_eq!(places.running(&op("Place"), &group("green"), always), 0);
    assert_eq!(places.running(&op("Amend"), &group("blue"), always), 0);
}

#[test]
fn an_attempt_that_left_counts_no_more_and_leaving_twice_changes_nothing() {
    let mut places = GroupPlacesState::default();
    let (first, second) = (attempt(), attempt());
    places.enter(op("Place"), group("blue"), first.clone());
    places.enter(op("Place"), group("blue"), second);

    places.leave(&first);
    places.leave(&first);

    assert_eq!(places.running(&op("Place"), &group("blue"), always), 1);
}

#[test]
fn an_attempt_that_does_not_hold_its_place_is_not_counted_and_is_forgotten_by_a_prune() {
    let mut places = GroupPlacesState::default();
    let (kept, lapsed) = (attempt(), attempt());
    places.enter(op("Place"), group("blue"), kept.clone());
    places.enter(op("Place"), group("blue"), lapsed);
    let holds = |attempt: &AttemptRef| *attempt == kept;

    assert_eq!(places.running(&op("Place"), &group("blue"), holds), 1);
    places.prune(&op("Place"), &group("blue"), holds);

    assert_eq!(places.running(&op("Place"), &group("blue"), always), 1);
    places.prune(&op("Place"), &group("green"), holds);
}

#[test]
fn an_orphaned_place_whose_lease_has_lapsed_is_forgotten_whatever_the_op_limits() {
    let mut places = GroupPlacesState::default();
    let (op, group, attempt) = (op("Create"), group("g"), attempt());
    let lapsing = Ts::try_from(1_000_000).unwrap();
    places.enter(op.clone(), group.clone(), attempt.clone());
    places.orphan(attempt, lapsing);

    places.forget_lapsed_orphans(Ts::try_from(999_999).unwrap());
    assert_eq!(
        places.leased(&op, &group, Ts::try_from(999_999).unwrap(), |_| false),
        1
    );

    places.forget_lapsed_orphans(lapsing);
    assert_eq!(
        places.running(&op, &group, always),
        0,
        "the set holds nothing of it"
    );
    assert!(places.orphaned.is_empty());
}
