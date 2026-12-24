use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_backend::BackendError;
use ostrel_backend::types::{
    BranchTarget, CollectRule, DispatchSpec, InstancePreference, MAX_BACKEND_TIME_MICROS,
    QueueGroup, SessionId, SpanId, Target,
};
use ostrel_gateway_proto::identifiers::{AttemptNumber, Branch, CallId, GroupName};
use ostrel_values::Ts;

use super::Dispatching;

fn group(name: &str) -> GroupName {
    name.parse().unwrap()
}

fn span(byte: u8) -> SpanId {
    SpanId::try_from([byte; 8]).unwrap()
}

fn spec(target: Target) -> DispatchSpec {
    DispatchSpec {
        target,
        attempt: AttemptNumber::try_from(2).unwrap(),
        queue_expires_at: Ts::try_from(5_000_000).unwrap(),
        avoid_session: None,
        collect: None,
        prefer: None,
    }
}

fn to_group(name: &str) -> DispatchSpec {
    spec(Target::Group {
        branch: Branch::Unicast,
        group: group(name),
        span_id: span(1),
    })
}

fn broadcast(names: &[&str], collect: Option<CollectRule>) -> DispatchSpec {
    DispatchSpec {
        collect,
        ..spec(Target::Broadcast {
            branches: names
                .iter()
                .enumerate()
                .map(|(index, name)| BranchTarget {
                    group: group(name),
                    span_id: span(u8::try_from(index).unwrap() + 1),
                })
                .collect(),
        })
    }
}

fn refused(spec: &DispatchSpec) -> String {
    let call_id = CallId::generate();
    match Dispatching::new(call_id, spec) {
        Err(BackendError::Invalid { detail }) => detail.replace(&call_id.to_string(), "<call>"),
        other => format!("not refused as invalid: {other:?}"),
    }
}

#[test]
fn a_dispatch_to_one_group_carries_the_attempt_the_expiry_the_session_to_avoid_and_the_span() {
    let mut to_one = to_group("default");
    to_one.avoid_session = Some(SessionId::try_from("session-a").unwrap());

    let dispatching = Dispatching::new(CallId::generate(), &to_one).unwrap();

    assert!(dispatching.is_to_one_group());
    assert_eq!(
        (
            dispatching.group().clone(),
            dispatching.attempt(),
            dispatching.queue_expires_at(),
            dispatching.avoid_session().to_owned(),
            dispatching.span_id().to_owned(),
            dispatching.prefer_labels().cloned(),
            dispatching.prefer_wait(),
        ),
        (
            QueueGroup::Group(group("default")),
            2,
            5_000_000,
            "session-a".to_owned(),
            span(1).to_string(),
            None,
            None
        )
    );
}

#[test]
fn only_a_unicast_dispatch_to_the_queue_of_a_group_is_a_dispatch_to_one_group() {
    let unassigned = spec(Target::Unassigned {
        allowed_groups: None,
        span_id: span(1),
    });
    let branch = spec(Target::Group {
        branch: Branch::Group(group("eu")),
        group: group("eu"),
        span_id: span(1),
    });

    let unassigned = Dispatching::new(CallId::generate(), &unassigned).unwrap();
    let branch = Dispatching::new(CallId::generate(), &branch).unwrap();
    let every = Dispatching::new(
        CallId::generate(),
        &broadcast(&["eu"], Some(CollectRule::All)),
    )
    .unwrap();

    assert_eq!(
        (
            unassigned.is_to_one_group(),
            branch.is_to_one_group(),
            every.is_to_one_group()
        ),
        (false, false, false)
    );
    assert_eq!(unassigned.group(), &QueueGroup::Unassigned);
}

#[test]
fn a_branch_is_retried_in_its_own_group_only() {
    let other = spec(Target::Group {
        branch: Branch::Group(group("eu")),
        group: group("us"),
        span_id: span(1),
    });

    assert_eq!(
        refused(&other),
        "branch eu of call <call> is retried in group us, not its own"
    );
}

#[test]
fn a_collect_policy_goes_with_a_broadcast_and_a_broadcast_needs_one() {
    let mut collecting = to_group("default");
    collecting.collect = Some(CollectRule::All);

    assert_eq!(
        refused(&collecting),
        "a Collect Policy goes with a Broadcast target only: call <call> is dispatched to one group"
    );
    assert_eq!(
        refused(&broadcast(&["eu"], None)),
        "a Broadcast of call <call> needs a Collect Policy"
    );
}

#[test]
fn a_broadcast_names_at_least_one_group_and_no_group_twice() {
    assert_eq!(
        refused(&broadcast(&[], Some(CollectRule::All))),
        "a Broadcast of call <call> has no group"
    );
    assert_eq!(
        refused(&broadcast(&["eu", "us", "eu"], Some(CollectRule::All))),
        "a Broadcast of call <call> names group eu twice"
    );
}

#[test]
fn a_quorum_is_reachable_by_the_branches_when_it_does_not_exceed_them() {
    let quorum = |votes: u32| CollectRule::Quorum(NonZeroU32::new(votes).unwrap());

    assert_eq!(
        refused(&broadcast(&["eu", "us"], Some(quorum(3)))),
        "a quorum of 3 cannot be reached by the 2 branches of call <call>"
    );
    assert!(
        Dispatching::new(
            CallId::generate(),
            &broadcast(&["eu", "us"], Some(quorum(2)))
        )
        .is_ok()
    );
    assert!(
        Dispatching::new(
            CallId::generate(),
            &broadcast(&["eu", "us"], Some(quorum(1)))
        )
        .is_ok()
    );
}

#[test]
fn a_preference_goes_with_one_group_and_never_with_every_group_or_a_branch() {
    let prefer = Some(InstancePreference {
        labels: BTreeMap::from([("zone".to_owned(), "a".to_owned())]),
        wait: Duration::from_millis(40),
    });
    let mut with_broadcast = broadcast(&["eu"], Some(CollectRule::All));
    with_broadcast.prefer.clone_from(&prefer);
    let mut with_branch = spec(Target::Group {
        branch: Branch::Group(group("eu")),
        group: group("eu"),
        span_id: span(1),
    });
    with_branch.prefer.clone_from(&prefer);
    let mut to_one = to_group("default");
    to_one.prefer = prefer;

    let preferring = Dispatching::new(CallId::generate(), &to_one).unwrap();

    let text =
        "a Broadcast of call <call> dispatches to every group and takes no instance preference";
    assert_eq!(refused(&with_broadcast), text);
    assert_eq!(refused(&with_branch), text);
    assert_eq!(
        (
            preferring.prefer_labels().cloned(),
            preferring.prefer_wait()
        ),
        (Some(vec!["zone".to_owned(), "a".to_owned()]), Some(40_000))
    );
}

#[test]
fn a_preference_of_no_labels_is_a_wait_without_labels() {
    let mut to_one = to_group("default");
    to_one.prefer = Some(InstancePreference {
        labels: BTreeMap::new(),
        wait: Duration::from_micros(7),
    });

    let dispatching = Dispatching::new(CallId::generate(), &to_one).unwrap();

    assert_eq!(
        (
            dispatching.prefer_labels().cloned(),
            dispatching.prefer_wait()
        ),
        (None, Some(7))
    );
}

#[test]
fn a_queue_expiry_is_within_the_backend_time_range_up_to_its_last_microsecond() {
    let mut last = to_group("default");
    last.queue_expires_at = Ts::try_from(MAX_BACKEND_TIME_MICROS).unwrap();
    let mut beyond = to_group("default");
    beyond.queue_expires_at = Ts::try_from(MAX_BACKEND_TIME_MICROS + 1).unwrap();

    assert!(Dispatching::new(CallId::generate(), &last).is_ok());
    assert_eq!(
        refused(&beyond),
        format!(
            "the queue expiry {} of call <call> is beyond the backend time range",
            beyond.queue_expires_at
        )
    );
}
