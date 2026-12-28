use ostrel_gateway_proto::identifiers::{AttemptNumber, Branch};
use ostrel_gateway_proto::ostrel::Dispatch;

use super::*;
use crate::state::test_support::{create, deadline_after, group, new_call, ts};

fn admitted(dispatch: Dispatch) -> Stored {
    let mut call = new_call(&create(), ts(10_000));
    call.record.policy.as_mut().unwrap().dispatch = dispatch.into();
    let snapshot = CallSnapshot::parse(&call).unwrap();
    Stored::admit(call.clone(), snapshot, deadline_after(&call, ts(0)), ts(0))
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
fn a_unicast_call_and_a_broadcast_before_its_dispatch_each_have_the_one_unicast_branch() {
    let unicast = admitted(Dispatch::Unicast);
    let broadcast = admitted(Dispatch::Broadcast);

    assert!(unicast.engine(&Branch::Unicast).is_some());
    assert!(unicast.engine(&Branch::Group(group("eu"))).is_none());
    assert!(broadcast.engine(&Branch::Unicast).is_none());
    assert_eq!(
        broadcast
            .record()
            .branches
            .iter()
            .map(|branch| branch.branch.clone())
            .collect::<Vec<_>>(),
        vec![Branch::Unicast]
    );
    assert_eq!(unicast.state(), CallState::Admitted);
    assert_eq!(broadcast.state(), CallState::Admitted);
}

#[test]
fn a_fail_of_a_unicast_call_by_branch_or_as_a_whole_needs_a_live_attempt() {
    let mut unicast = admitted(Dispatch::Unicast);
    let outcome = crate::state::outcomes::of_code(
        ostrel_gateway_proto::ostrel::gateway::v1::OutcomeCode::NoResponders,
    );

    assert!(
        unicast
            .fail_branch(
                &Branch::Group(group("eu")),
                AttemptNumber::FIRST,
                &outcome,
                &Next::Final,
                ts(1)
            )
            .is_none()
    );
    assert!(
        unicast
            .fail_branch(
                &Branch::Unicast,
                AttemptNumber::FIRST,
                &outcome,
                &Next::Final,
                ts(1)
            )
            .is_none(),
        "the unicast branch of a call no attempt of which is running is failed by naming its attempt"
    );
    assert!(unicast.fail(&outcome, &Next::Final, ts(1)).is_none());
}
