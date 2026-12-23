use ostrel_gateway_proto::identifiers::{
    AttemptNumber, AttemptRef, Branch, CallId, GroupName, OpId,
};
use ostrel_values::NodeId;

use super::*;
use crate::types::{CallState, Seq, StreamDirection, StreamRef};

fn op() -> OpId {
    "acme.orders.v1.Orders/Create".parse().unwrap()
}

fn group(name: &str) -> GroupName {
    name.parse().unwrap()
}

fn call_id() -> CallId {
    "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f".parse().unwrap()
}

fn node_id() -> NodeId {
    "n_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f".parse().unwrap()
}

#[test]
fn contracts_channel_is_named_contracts() {
    assert_eq!(Channel::Contracts.name(), "contracts");
}

#[test]
fn membership_channel_is_named_membership() {
    assert_eq!(Channel::Membership.name(), "membership");
}

#[test]
fn group_queue_channel_is_named_after_op_and_group() {
    let channel = Channel::Queue {
        op: op(),
        group: QueueGroup::Group(group("eu-west")),
    };

    assert_eq!(channel.name(), "queue:acme.orders.v1.Orders/Create:eu-west");
}

#[test]
fn unassigned_queue_channel_uses_the_star_group() {
    let channel = Channel::Queue {
        op: op(),
        group: QueueGroup::Unassigned,
    };

    assert_eq!(channel.name(), "queue:acme.orders.v1.Orders/Create:*");
}

#[test]
fn call_channel_is_named_after_the_call_id() {
    assert_eq!(
        Channel::Call(call_id()).name(),
        "call:c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f"
    );
}

#[test]
fn node_channel_is_named_after_the_node_id() {
    assert_eq!(
        Channel::Node(node_id()).name(),
        "node:n_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f"
    );
}

#[test]
fn channel_displays_its_name() {
    assert_eq!(Channel::Membership.to_string(), "membership");
}

#[test]
fn unassigned_queue_group_displays_as_star() {
    assert_eq!(QueueGroup::Unassigned.to_string(), "*");
}

#[test]
fn group_queue_group_displays_its_group_name() {
    assert_eq!(QueueGroup::Group(group("eu")).to_string(), "eu");
}

#[test]
fn queue_channels_of_a_group_and_the_unassigned_queue_differ() {
    let group_queue = Channel::Queue {
        op: op(),
        group: QueueGroup::Group(group("eu")),
    };
    let unassigned_queue = Channel::Queue {
        op: op(),
        group: QueueGroup::Unassigned,
    };

    assert_ne!(group_queue.name(), unassigned_queue.name());
}

fn other_call_id() -> CallId {
    "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e70".parse().unwrap()
}

fn other_op() -> OpId {
    "acme.orders.v1.Orders/Cancel".parse().unwrap()
}

fn queue(op: OpId, group: QueueGroup) -> Channel {
    Channel::Queue { op, group }
}

fn enqueued(op: OpId, group: QueueGroup) -> Event {
    Event::Enqueued { op, group }
}

fn call_changed(call_id: CallId) -> Event {
    Event::CallChanged {
        call_id,
        state: CallState::Running,
    }
}

fn stream_activity(call_id: CallId) -> Event {
    Event::StreamActivity {
        stream: StreamRef {
            call_id,
            direction: StreamDirection::Down,
        },
    }
}

fn cancel_attempt() -> Event {
    Event::CancelAttempt {
        attempt: AttemptRef {
            call_id: call_id(),
            branch: Branch::Unicast,
            attempt: AttemptNumber::FIRST,
        },
        reason: "DEADLINE".to_owned(),
    }
}

fn every_event() -> Vec<Event> {
    vec![
        Event::ContractsChanged { seq: Seq::from(4) },
        Event::MembershipChanged { op: op() },
        enqueued(op(), QueueGroup::Group(group("eu"))),
        call_changed(call_id()),
        cancel_attempt(),
        stream_activity(call_id()),
    ]
}

/// The events of [`every_event`] that `channel` carries.
fn carried_by(channel: &Channel) -> Vec<Event> {
    every_event()
        .into_iter()
        .filter(|event| channel.carries(event))
        .collect()
}

#[test]
fn the_contracts_channel_carries_only_contract_changes() {
    assert_eq!(
        carried_by(&Channel::Contracts),
        vec![Event::ContractsChanged { seq: Seq::from(4) }]
    );
}

#[test]
fn the_membership_channel_carries_only_membership_changes() {
    assert_eq!(
        carried_by(&Channel::Membership),
        vec![Event::MembershipChanged { op: op() }]
    );
}

#[test]
fn a_queue_channel_carries_only_enqueued_events_of_its_own_op_and_queue() {
    let eu = queue(op(), QueueGroup::Group(group("eu")));

    assert_eq!(
        carried_by(&eu),
        vec![enqueued(op(), QueueGroup::Group(group("eu")))]
    );
    assert!(!eu.carries(&enqueued(other_op(), QueueGroup::Group(group("eu")))));
    assert!(!eu.carries(&enqueued(op(), QueueGroup::Group(group("us")))));
    assert!(!eu.carries(&enqueued(op(), QueueGroup::Unassigned)));
}

#[test]
fn the_unassigned_queue_channel_carries_enqueued_events_of_the_unassigned_queue() {
    let unassigned = queue(op(), QueueGroup::Unassigned);

    assert!(unassigned.carries(&enqueued(op(), QueueGroup::Unassigned)));
    assert!(!unassigned.carries(&enqueued(op(), QueueGroup::Group(group("eu")))));
}

#[test]
fn a_call_channel_carries_only_changes_and_stream_activity_of_its_own_call() {
    let call = Channel::Call(call_id());

    assert_eq!(
        carried_by(&call),
        vec![call_changed(call_id()), stream_activity(call_id())]
    );
    assert!(!call.carries(&call_changed(other_call_id())));
    assert!(!call.carries(&stream_activity(other_call_id())));
}

#[test]
fn a_node_channel_carries_only_cancels_of_attempts() {
    assert_eq!(
        carried_by(&Channel::Node(node_id())),
        vec![cancel_attempt()]
    );
}

#[test]
fn no_channel_carries_a_delivery_notice_because_a_subscription_makes_it_and_nothing_publishes_it() {
    let channels = [
        Channel::Contracts,
        Channel::Membership,
        queue(op(), QueueGroup::Unassigned),
        Channel::Call(call_id()),
        Channel::Node(node_id()),
    ];

    for channel in channels {
        for notice in [Delivery::Interrupted, Delivery::Resumed] {
            assert!(
                !channel.carries(&Event::Delivery(notice)),
                "{channel} carries {notice:?}"
            );
        }
    }
}
