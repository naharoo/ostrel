use std::ops::Range;

use ostrel_gateway_proto::identifiers::{SLOT_COUNT, Slot};

use super::*;

fn map(shards: u16) -> SlotMap {
    SlotMap::new(ShardCount::new(shards).unwrap())
}

fn slot(value: u16) -> Slot {
    Slot::new(value).unwrap()
}

#[test]
fn no_shards_is_refused() {
    assert_eq!(ShardCount::new(0), Err(SlotMapError::NoShards));
}

#[test]
fn more_shards_than_slots_is_refused() {
    assert_eq!(
        ShardCount::new(1025),
        Err(SlotMapError::MoreShardsThanSlots { found: 1025 })
    );
    assert_eq!(
        ShardCount::new(u16::MAX),
        Err(SlotMapError::MoreShardsThanSlots { found: u16::MAX })
    );
}

#[test]
fn one_shard_and_one_shard_per_slot_are_the_bounds() {
    assert_eq!(ShardCount::new(1).unwrap().get(), 1);
    assert_eq!(ShardCount::new(1024).unwrap().get(), 1024);
}

#[test]
fn one_shard_holds_every_slot() {
    let map = map(1);
    assert_eq!(map.shard_of(slot(0)), ShardIndex::new(0));
    assert_eq!(map.shard_of(slot(1023)), ShardIndex::new(0));
    assert_eq!(map.slots_of(ShardIndex::new(0)), Some(0..1024));
}

#[test]
fn four_shards_hold_a_quarter_each() {
    let map = map(4);
    assert_eq!(map.slots_of(ShardIndex::new(0)), Some(0..256));
    assert_eq!(map.slots_of(ShardIndex::new(1)), Some(256..512));
    assert_eq!(map.slots_of(ShardIndex::new(2)), Some(512..768));
    assert_eq!(map.slots_of(ShardIndex::new(3)), Some(768..1024));
    assert_eq!(map.shard_of(slot(255)), ShardIndex::new(0));
    assert_eq!(map.shard_of(slot(256)), ShardIndex::new(1));
    assert_eq!(map.shard_of(slot(767)), ShardIndex::new(2));
    assert_eq!(map.shard_of(slot(768)), ShardIndex::new(3));
}

#[test]
fn three_shards_split_the_slots_into_ranges_that_differ_by_one() {
    let map = map(3);
    assert_eq!(map.slots_of(ShardIndex::new(0)), Some(0..342));
    assert_eq!(map.slots_of(ShardIndex::new(1)), Some(342..683));
    assert_eq!(map.slots_of(ShardIndex::new(2)), Some(683..1024));
    assert_eq!(map.shard_of(slot(341)), ShardIndex::new(0));
    assert_eq!(map.shard_of(slot(342)), ShardIndex::new(1));
    assert_eq!(map.shard_of(slot(682)), ShardIndex::new(1));
    assert_eq!(map.shard_of(slot(683)), ShardIndex::new(2));
}

#[test]
fn a_shard_per_slot_gives_each_slot_its_own_shard() {
    let map = map(1024);
    assert_eq!(map.shard_of(slot(0)), ShardIndex::new(0));
    assert_eq!(map.shard_of(slot(1023)), ShardIndex::new(1023));
    assert_eq!(map.slots_of(ShardIndex::new(5)), Some(5..6));
}

#[test]
fn a_shard_the_map_does_not_have_holds_no_slots() {
    assert_eq!(map(4).slots_of(ShardIndex::new(4)), None);
}

#[test]
fn the_home_shard_is_the_one_holding_slot_zero() {
    for shards in [1, 2, 3, 4, 7, 1024] {
        let map = map(shards);
        assert_eq!(map.home_shard(), map.shard_of(Slot::HOME));
        assert_eq!(map.home_shard(), ShardIndex::new(0));
    }
}

#[test]
fn the_map_says_how_many_shards_it_has_and_lists_them_in_order() {
    let map = map(3);
    assert_eq!(map.shard_count(), ShardCount::new(3).unwrap());
    assert_eq!(
        map.shards().collect::<Vec<_>>(),
        vec![ShardIndex::new(0), ShardIndex::new(1), ShardIndex::new(2)]
    );
}

#[test]
fn a_shard_index_displays_as_its_number() {
    assert_eq!(ShardIndex::new(7).to_string(), "7");
}

#[test]
fn the_ranges_partition_the_slots_in_order() {
    for shards in 1u16..=1024 {
        let map = map(shards);
        let mut next = 0u16;
        let (mut smallest, mut largest) = (u16::MAX, 0u16);
        for shard in map.shards() {
            let range = map.slots_of(shard).unwrap();
            assert_eq!(range.start, next, "{shards} shards");
            assert!(range.end > range.start, "{shards} shards");
            let width = range.end - range.start;
            smallest = smallest.min(width);
            largest = largest.max(width);
            next = range.end;
        }
        assert_eq!(next, SLOT_COUNT, "{shards} shards");
        assert!(largest - smallest <= 1, "{shards} shards");
    }
}

#[test]
fn a_slot_is_in_the_range_of_the_shard_that_holds_it() {
    for shards in 1u16..=1024 {
        let map = map(shards);
        for value in 0..SLOT_COUNT {
            let range = map.slots_of(map.shard_of(slot(value))).unwrap();
            assert!(range.contains(&value), "{shards} shards, slot {value}");
        }
    }
}

#[test]
fn shards_that_do_not_divide_the_slots_evenly_hold_these_literal_ranges() {
    let held = |shards: u16| -> Vec<Range<u16>> {
        let map = map(shards);
        map.shards()
            .map(|shard| map.slots_of(shard).unwrap())
            .collect()
    };

    assert_eq!(held(3), vec![0..342, 342..683, 683..1024]);
    assert_eq!(
        held(5),
        vec![0..205, 205..410, 410..615, 615..820, 820..1024]
    );
    let map = map(3);
    for (value, shard) in [(341, 0), (342, 1), (682, 1), (683, 2), (1023, 2)] {
        assert_eq!(
            map.shard_of(slot(value)),
            ShardIndex::new(shard),
            "slot {value}"
        );
    }
}

#[test]
fn four_shards_hold_the_four_quarters_of_the_slots() {
    let map = map(4);
    let held: Vec<_> = map
        .shards()
        .map(|shard| map.slots_of(shard).unwrap())
        .collect();
    assert_eq!(held, vec![0..256, 256..512, 512..768, 768..1024]);
    assert_eq!(map.shard_of(slot(255)), ShardIndex::new(0));
    assert_eq!(map.shard_of(slot(256)), ShardIndex::new(1));
    assert_eq!(map.shard_of(slot(1023)), ShardIndex::new(3));
}
