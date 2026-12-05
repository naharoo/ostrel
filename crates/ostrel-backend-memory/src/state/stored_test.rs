use ostrel_proto::identifiers::Branch;
use ostrel_proto::ostrel::Dispatch;

use super::*;
use crate::state::test_support::{create, group, new_call, ts};

fn admitted(dispatch: Dispatch) -> Stored {
    let mut call = new_call(&create(), ts(10_000));
    call.record.policy.as_mut().unwrap().dispatch = dispatch.into();
    let snapshot = CallSnapshot::parse(&call).unwrap();
    Stored::admit(call, snapshot, ts(0))
}

#[test]
fn a_call_is_stored_by_what_its_policy_dispatches_to() {
    assert!(matches!(admitted(Dispatch::Unicast), Stored::Unicast(_)));
    assert!(matches!(
        admitted(Dispatch::Broadcast),
        Stored::Broadcast(_)
    ));
}

#[test]
fn a_unicast_call_has_one_branch_and_a_broadcast_before_its_dispatch_has_none() {
    let unicast = admitted(Dispatch::Unicast);
    let broadcast = admitted(Dispatch::Broadcast);

    assert!(unicast.engine(&Branch::Unicast).is_some());
    assert!(unicast.engine(&Branch::Group(group("eu"))).is_none());
    assert!(broadcast.engine(&Branch::Unicast).is_none());
    assert_eq!(broadcast.record().branches, Vec::new());
    assert_eq!(unicast.state(), CallState::Admitted);
    assert_eq!(broadcast.state(), CallState::Admitted);
}

#[test]
fn a_branch_fail_names_the_unicast_branch_only_for_a_unicast_call() {
    let mut unicast = admitted(Dispatch::Unicast);
    let outcome = crate::state::outcomes::of_code(
        ostrel_proto::ostrel::gateway::v1::OutcomeCode::NoResponders,
    );

    assert!(
        unicast
            .fail(
                Some(&Branch::Group(group("eu"))),
                &outcome,
                &Next::Final,
                ts(1)
            )
            .is_none()
    );
    assert!(
        unicast
            .fail(Some(&Branch::Unicast), &outcome, &Next::Final, ts(1))
            .is_some()
    );
}
