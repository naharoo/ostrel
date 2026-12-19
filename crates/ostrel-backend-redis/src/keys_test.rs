use ostrel_backend::types::{Channel, QueueGroup};
use ostrel_gateway_proto::identifiers::NodeId;

use super::*;

#[test]
fn a_key_prefix_must_not_be_empty() {
    assert_eq!(KeyPrefix::new(""), Err(KeyPrefixError::Empty));
}

#[test]
fn a_key_prefix_shows_as_its_text() {
    assert_eq!(KeyPrefix::new("ostrel:").unwrap().to_string(), "ostrel:");
}

#[test]
fn the_layout_key_is_meta_layout_under_the_prefix() {
    let keys = Keys::new(KeyPrefix::new("ostrel:").unwrap());

    assert_eq!(keys.layout(), "ostrel:meta:layout");
}

#[test]
fn the_prefix_is_used_verbatim_without_a_separator_of_its_own() {
    let keys = Keys::new(KeyPrefix::new("tenant-a/").unwrap());

    assert_eq!(keys.layout(), "tenant-a/meta:layout");
}

#[test]
fn an_empty_prefix_is_reported_as_such() {
    assert_eq!(
        KeyPrefixError::Empty.to_string(),
        "the Redis key prefix must not be empty"
    );
}

#[test]
fn a_notification_channel_is_its_name_under_the_prefix() {
    let keys = Keys::new(KeyPrefix::new("ostrel:").unwrap());
    let op = "acme.orders.v1.Orders/Create".parse().unwrap();

    assert_eq!(keys.channel(&Channel::Contracts), "ostrel:contracts");
    assert_eq!(keys.channel(&Channel::Membership), "ostrel:membership");
    assert_eq!(
        keys.channel(&Channel::Queue {
            op,
            group: QueueGroup::Unassigned
        }),
        "ostrel:queue:acme.orders.v1.Orders/Create:*"
    );
}

#[test]
fn keys_know_their_prefix() {
    let keys = Keys::new(KeyPrefix::new("tenant-a/").unwrap());

    assert_eq!(keys.prefix(), &KeyPrefix::new("tenant-a/").unwrap());
}

#[test]
fn the_calls_of_a_node_are_a_set_named_by_the_node_under_the_prefix() {
    let keys = Keys::new(KeyPrefix::new("p:").unwrap());
    let node_id = NodeId::generate();

    assert_eq!(keys.node_calls(&node_id), format!("p:calls:node:{node_id}"));
}
