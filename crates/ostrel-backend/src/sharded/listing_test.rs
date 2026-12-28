use super::*;

fn fetched(items: &[u32], more: bool) -> Fetched<u32> {
    Fetched {
        items: items.to_vec(),
        more,
    }
}

#[test]
fn the_merge_takes_the_smallest_keys_first_and_reports_what_is_left() {
    let merged = merge(
        vec![fetched(&[1, 4, 6], false), fetched(&[2, 3, 9], false)],
        4,
        |item| *item,
    );

    assert_eq!(merged.items, vec![1, 2, 3, 4]);
    assert!(merged.more);
}

#[test]
fn a_merge_that_takes_everything_there_is_has_nothing_left() {
    let merged = merge(
        vec![fetched(&[1, 4], false), fetched(&[2], false)],
        3,
        |item| *item,
    );

    assert_eq!(merged.items, vec![1, 2, 4]);
    assert!(!merged.more);
}

#[test]
fn a_shard_with_more_beyond_its_page_leaves_more_though_the_merge_took_all_its_items() {
    let merged = merge(
        vec![fetched(&[1, 2], true), fetched(&[], false)],
        2,
        |item| *item,
    );

    assert_eq!(merged.items, vec![1, 2]);
    assert!(merged.more);
}

#[test]
fn equal_keys_come_out_in_the_order_of_the_shards() {
    let merged = merge(
        vec![fetched(&[10, 30], false), fetched(&[11, 31], false)],
        4,
        |item| *item / 10,
    );

    assert_eq!(merged.items, vec![10, 11, 30, 31]);
}

#[test]
fn shards_with_nothing_list_nothing() {
    let merged = merge(
        vec![fetched(&[], false), fetched(&[], false)],
        3,
        |item: &u32| *item,
    );

    assert_eq!(merged.items, Vec::<u32>::new());
    assert!(!merged.more);
}

#[test]
fn no_shard_lists_nothing() {
    let merged = merge(Vec::<Fetched<u32>>::new(), 3, |item: &u32| *item);

    assert_eq!(merged.items, Vec::<u32>::new());
    assert!(!merged.more);
}
