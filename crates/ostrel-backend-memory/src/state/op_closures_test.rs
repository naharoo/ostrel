use ostrel_backend::types::{ClosureOwner, OpsClosing};
use ostrel_gateway_proto::identifiers::OpId;
use ostrel_values::NodeId;

use super::super::test_support::{create, ts};
use super::{OpClosureState, OpClosuresState};

fn owner() -> ClosureOwner {
    ClosureOwner::of_deletion(&NodeId::generate())
}

fn ops() -> Vec<OpId> {
    vec![create()]
}

#[test]
fn a_closed_op_is_closed_until_its_lease_passes_and_lapsed_after_it_until_reopened() {
    let mut closures = OpClosuresState::default();
    let by = owner();
    assert_eq!(
        closures.close(&by, ops(), ts(2_000), ts(1_000)),
        OpsClosing::Closed
    );

    assert_eq!(
        closures.state_of(&create(), ts(1_999)),
        OpClosureState::Closed
    );
    assert_eq!(
        closures.state_of(&create(), ts(2_000)),
        OpClosureState::Lapsed
    );
    assert!(closures.is_closed_for(&by, ops(), ts(1_999)));
    assert!(!closures.is_closed_for(&by, ops(), ts(2_000)));
}

#[test]
fn a_closure_within_its_lease_is_occupied_for_another_owner_and_unchanged() {
    let mut closures = OpClosuresState::default();
    let first = owner();
    closures.close(&first, ops(), ts(2_000), ts(1_000));

    let second = owner();
    assert_eq!(
        closures.close(&second, ops(), ts(9_000), ts(1_500)),
        OpsClosing::Occupied
    );

    assert!(closures.is_closed_for(&first, ops(), ts(1_999)));
    assert!(!closures.is_closed_for(&second, ops(), ts(1_999)));
}

#[test]
fn a_closure_whose_lease_has_passed_is_taken_over_and_the_first_owner_is_no_longer_closed_for() {
    let mut closures = OpClosuresState::default();
    let first = owner();
    closures.close(&first, ops(), ts(2_000), ts(1_000));

    let second = owner();
    assert_eq!(
        closures.close(&second, ops(), ts(5_000), ts(2_000)),
        OpsClosing::Closed
    );

    assert!(!closures.is_closed_for(&first, ops(), ts(2_500)));
    assert!(closures.is_closed_for(&second, ops(), ts(2_500)));
}

#[test]
fn only_the_owner_reopens_a_closure() {
    let mut closures = OpClosuresState::default();
    let by = owner();
    closures.close(&by, ops(), ts(2_000), ts(1_000));

    closures.reopen(&owner(), ops());
    assert_eq!(
        closures.state_of(&create(), ts(1_500)),
        OpClosureState::Closed
    );

    closures.reopen(&by, ops());
    assert_eq!(
        closures.state_of(&create(), ts(1_500)),
        OpClosureState::Open
    );
}

#[test]
fn closing_again_as_the_owner_renews_the_lease() {
    let mut closures = OpClosuresState::default();
    let by = owner();
    closures.close(&by, ops(), ts(2_000), ts(1_000));
    assert_eq!(
        closures.close(&by, ops(), ts(4_000), ts(1_500)),
        OpsClosing::Closed
    );
    assert!(closures.is_closed_for(&by, ops(), ts(3_000)));
}

#[test]
fn only_a_lapsed_closure_is_cleared_without_its_owner() {
    let mut closures = OpClosuresState::default();
    closures.close(&owner(), ops(), ts(2_000), ts(1_000));

    closures.clear_lapsed(ops(), ts(1_500));
    assert_eq!(
        closures.state_of(&create(), ts(1_500)),
        OpClosureState::Closed
    );

    closures.clear_lapsed(ops(), ts(2_000));
    assert_eq!(
        closures.state_of(&create(), ts(2_000)),
        OpClosureState::Open
    );
}
