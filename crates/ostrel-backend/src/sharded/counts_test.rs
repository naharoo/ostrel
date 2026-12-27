use std::collections::BTreeMap;

use ostrel_gateway_proto::identifiers::{GroupName, OpId};

use super::*;
use crate::types::QueueGroup;

fn op(text: &str) -> OpId {
    text.parse().unwrap()
}

fn group(text: &str) -> GroupName {
    text.parse().unwrap()
}

fn counts(
    in_flight: &[(&str, u64)],
    depth: &[(&str, &str, u64)],
    registrations: &[(&str, &str, u64)],
    credits: &[(&str, &str, u64)],
) -> ClusterCounts {
    ClusterCounts {
        calls_in_flight: in_flight.iter().map(|(o, n)| (op(o), *n)).collect(),
        queue_depth: depth
            .iter()
            .map(|(o, g, n)| ((op(o), QueueGroup::Group(group(g))), *n))
            .collect(),
        registrations: registrations
            .iter()
            .map(|(o, g, n)| ((op(o), group(g)), *n))
            .collect(),
        free_credits: credits
            .iter()
            .map(|(o, g, n)| ((op(o), group(g)), *n))
            .collect(),
    }
}

const ORDERS: &str = "acme.orders.v1.Orders/Create";
const BILLS: &str = "acme.orders.v1.Orders/Bill";

#[test]
fn the_calls_in_flight_and_the_queue_depth_of_the_shards_add_up() {
    let merged = merge_counts(vec![
        counts(&[(ORDERS, 2)], &[(ORDERS, "workers", 1)], &[], &[]),
        counts(
            &[(ORDERS, 3), (BILLS, 1)],
            &[(ORDERS, "workers", 4)],
            &[],
            &[],
        ),
    ]);

    assert_eq!(
        merged.calls_in_flight,
        BTreeMap::from([(op(ORDERS), 5), (op(BILLS), 1)])
    );
    assert_eq!(
        merged.queue_depth,
        BTreeMap::from([((op(ORDERS), QueueGroup::Group(group("workers"))), 5)])
    );
}

#[test]
fn the_registrations_are_those_every_shard_holds_not_their_sum() {
    let merged = merge_counts(vec![
        counts(&[], &[], &[(ORDERS, "workers", 2)], &[]),
        counts(&[], &[], &[(ORDERS, "workers", 2)], &[]),
        counts(&[], &[], &[(ORDERS, "workers", 2)], &[]),
    ]);

    assert_eq!(
        merged.registrations,
        BTreeMap::from([((op(ORDERS), group("workers")), 2)])
    );
}

#[test]
fn the_free_credits_are_the_fewest_a_shard_that_has_the_group_leaves() {
    let merged = merge_counts(vec![
        counts(
            &[],
            &[],
            &[],
            &[(ORDERS, "workers", 5), (BILLS, "workers", 2)],
        ),
        counts(&[], &[], &[], &[(ORDERS, "workers", 3)]),
    ]);

    assert_eq!(
        merged.free_credits,
        BTreeMap::from([
            ((op(ORDERS), group("workers")), 3),
            ((op(BILLS), group("workers")), 2)
        ])
    );
}

#[test]
fn the_counts_of_one_shard_are_its_own() {
    let own = counts(
        &[(ORDERS, 2)],
        &[(ORDERS, "workers", 1)],
        &[(ORDERS, "workers", 3)],
        &[(ORDERS, "workers", 4)],
    );

    assert_eq!(merge_counts(vec![own.clone()]), own);
}

#[test]
fn no_shard_counts_nothing() {
    assert_eq!(merge_counts(Vec::new()), ClusterCounts::default());
}
