use ostrel_backend::types::{Capabilities, QueueGroup};
use ostrel_gateway_proto::identifiers::CallId;

use super::*;
use crate::test_support::{group, op};

const CREATE: &str = "acme.orders.v1.Orders/Create";

fn capabilities(notifications: bool) -> Capabilities {
    Capabilities {
        native_expiry: false,
        notifications,
        durable: false,
        multi_node: false,
        max_value_bytes: 1024,
    }
}

fn notified(node_id: NodeId) -> Subscriptions {
    Subscriptions::of_node(&capabilities(true), node_id)
}

#[test]
fn a_node_always_holds_the_contract_the_membership_and_its_own_channel() {
    let node_id = NodeId::generate();

    assert_eq!(
        notified(node_id).always(),
        vec![
            Channel::Contracts,
            Channel::Membership,
            Channel::Node(node_id),
        ],
        "contract changes, membership changes and the cancels of its own Sessions' attempts"
    );
}

#[test]
fn a_node_holds_the_channel_of_a_call_a_party_on_it_waits_on() {
    let call_id = CallId::generate();

    assert_eq!(
        notified(NodeId::generate()).of_call(call_id),
        vec![Channel::Call(call_id)]
    );
}

#[test]
fn a_local_registration_holds_its_group_queue_and_the_unassigned_queue_of_the_op() {
    let subscriptions = notified(NodeId::generate());

    assert_eq!(
        subscriptions.of_registration(&op(CREATE), &group()),
        vec![
            Channel::Queue {
                op: op(CREATE),
                group: QueueGroup::Group(group()),
            },
            Channel::Queue {
                op: op(CREATE),
                group: QueueGroup::Unassigned,
            },
        ],
        "its group may claim the op's unassigned invocations as well"
    );
}

#[test]
fn a_node_on_a_backend_that_publishes_nothing_holds_no_channel_at_all() {
    let subscriptions = Subscriptions::of_node(&capabilities(false), NodeId::generate());

    assert_eq!(
        subscriptions.always(),
        Vec::new(),
        "a subscription nothing ever feeds buys nothing; the polling fallbacks converge without one"
    );
    assert_eq!(subscriptions.of_call(CallId::generate()), Vec::new());
    assert_eq!(
        subscriptions.of_registration(&op(CREATE), &group()),
        Vec::new()
    );
}
