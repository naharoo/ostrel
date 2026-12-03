use ostrel_proto::identifiers::{CallId, GroupName, NodeId, OpId};

use super::*;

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
