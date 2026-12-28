use super::*;

fn all(max_value_bytes: u64) -> Capabilities {
    Capabilities {
        native_expiry: true,
        notifications: true,
        durable: true,
        multi_node: true,
        max_value_bytes,
    }
}

#[test]
fn a_feature_is_promised_only_when_every_shard_has_it() {
    let without = |one: fn(&mut Capabilities)| {
        let mut shard = all(100);
        one(&mut shard);
        what_every_shard_has([all(100), shard, all(100)].into_iter())
    };

    assert_eq!(
        without(|shard| shard.native_expiry = false),
        Capabilities {
            native_expiry: false,
            ..all(100)
        }
    );
    assert_eq!(
        without(|shard| shard.notifications = false),
        Capabilities {
            notifications: false,
            ..all(100)
        }
    );
    assert_eq!(
        without(|shard| shard.durable = false),
        Capabilities {
            durable: false,
            ..all(100)
        }
    );
    assert_eq!(
        without(|shard| shard.multi_node = false),
        Capabilities {
            multi_node: false,
            ..all(100)
        }
    );
}

#[test]
fn the_payload_the_router_keeps_is_the_smallest_any_shard_keeps() {
    assert_eq!(
        what_every_shard_has([all(300), all(100), all(200)].into_iter()),
        all(100)
    );
}

#[test]
fn no_shard_promises_nothing() {
    assert_eq!(
        what_every_shard_has(std::iter::empty()),
        Capabilities {
            native_expiry: false,
            notifications: false,
            durable: false,
            multi_node: false,
            max_value_bytes: 0
        }
    );
}
