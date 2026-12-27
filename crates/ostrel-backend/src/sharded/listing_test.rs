use super::*;

fn cursor(text: &str) -> Cursor {
    Cursor::try_from(text).unwrap()
}

fn limit(count: u32) -> NonZeroU32 {
    NonZeroU32::new(count).unwrap()
}

fn after(inner: Option<&str>, skip: u32) -> ShardCursor {
    ShardCursor::After {
        inner: inner.map(cursor),
        skip,
    }
}

fn fetched(items: &[u32], more: bool) -> Option<Fetched<u32>> {
    Some(Fetched {
        items: items.to_vec(),
        more,
    })
}

fn merged(shards: Vec<ShardCursor>) -> MergedCursor {
    MergedCursor(shards)
}

#[test]
fn a_listing_starts_at_the_start_of_every_shard() {
    let start = MergedCursor::start(3);

    for index in 0..3 {
        assert_eq!(start.shard(index), Some(&after(None, 0)));
    }
    assert_eq!(start.shard(3), None);
}

#[test]
fn a_shard_at_its_start_is_asked_for_the_limit_after_nothing() {
    assert_eq!(
        after(None, 0).page(limit(5)),
        Some(Page {
            after: None,
            limit: limit(5)
        })
    );
}

#[test]
fn a_shard_part_way_is_asked_for_what_it_skips_and_the_limit_after_its_cursor() {
    assert_eq!(
        after(Some("c1"), 3).page(limit(5)),
        Some(Page {
            after: Some(cursor("c1")),
            limit: limit(8)
        })
    );
}

#[test]
fn a_shard_that_is_done_is_not_asked() {
    assert_eq!(ShardCursor::Done.page(limit(5)), None);
}

#[test]
fn a_cursor_comes_back_as_it_was_encoded_whatever_the_text_of_its_parts() {
    let original = merged(vec![
        ShardCursor::Done,
        after(None, 0),
        after(Some("c_0192,f8.a4 é"), 17),
        after(Some("1:2"), u32::MAX),
    ]);

    assert_eq!(MergedCursor::decode(&original.encode(), 4), Ok(original));
}

#[test]
fn a_cursor_of_another_number_of_shards_is_foreign() {
    let three = MergedCursor::start(3).encode();

    assert_eq!(MergedCursor::decode(&three, 4), Err(ForeignCursor));
    assert_eq!(MergedCursor::decode(&three, 2), Err(ForeignCursor));
}

#[test]
fn text_that_no_listing_gave_is_foreign() {
    for text in ["", "x", "done,zz.0", ".x,.0", "00.-1,.0", "00,.0", "0g.1,.0", ".0.1,.0"] {
        assert_eq!(MergedCursor::decode(&cursor_or_skip(text), 2), Err(ForeignCursor), "{text:?}");
    }
}

fn cursor_or_skip(text: &str) -> Cursor {
    Cursor::try_from(if text.is_empty() { "-" } else { text }).unwrap()
}

#[test]
fn the_merge_takes_the_smallest_keys_first_and_each_shard_remembers_what_it_gave() {
    let from = MergedCursor::start(2);

    let (items, next) = merge(
        &from,
        vec![fetched(&[1, 4, 6], false), fetched(&[2, 3, 9], false)],
        4,
        |item| *item,
    );

    assert_eq!(items, vec![1, 2, 3, 4]);
    assert_eq!(next, Some(merged(vec![after(None, 2), after(None, 2)])));
}

#[test]
fn a_merge_continued_from_its_cursor_skips_what_it_gave_and_ends_when_every_shard_is_spent() {
    let from = merged(vec![after(None, 2), after(None, 2)]);

    let (items, next) = merge(
        &from,
        vec![fetched(&[1, 4, 6], false), fetched(&[2, 3, 9], false)],
        4,
        |item| *item,
    );

    assert_eq!(items, vec![6, 9]);
    assert_eq!(next, None);
}

#[test]
fn a_shard_keeps_the_cursor_it_was_asked_from_and_adds_what_it_gave() {
    let from = merged(vec![after(Some("c9"), 1), after(None, 0)]);

    let (items, next) = merge(
        &from,
        vec![fetched(&[0, 5, 6, 7], true), fetched(&[8], false)],
        2,
        |item| *item,
    );

    assert_eq!(items, vec![5, 6]);
    assert_eq!(
        next,
        Some(merged(vec![after(Some("c9"), 3), after(None, 0)]))
    );
}

#[test]
fn a_shard_with_more_beyond_its_page_is_not_done_though_the_merge_took_all_its_items() {
    let (items, next) = merge(
        &MergedCursor::start(1),
        vec![fetched(&[1, 2], true)],
        2,
        |item| *item,
    );

    assert_eq!(items, vec![1, 2]);
    assert_eq!(next, Some(merged(vec![after(None, 2)])));
}

#[test]
fn a_shard_that_is_done_gives_nothing_and_stays_done() {
    let from = merged(vec![ShardCursor::Done, after(None, 0)]);

    let (items, next) = merge(&from, vec![None, fetched(&[3, 4], false)], 1, |item| *item);

    assert_eq!(items, vec![3]);
    assert_eq!(next, Some(merged(vec![ShardCursor::Done, after(None, 1)])));
}

#[test]
fn equal_keys_come_out_in_the_order_of_the_shards() {
    let (items, _next) = merge(
        &MergedCursor::start(2),
        vec![fetched(&[10, 30], false), fetched(&[11, 31], false)],
        4,
        |item| *item / 10,
    );

    assert_eq!(items, vec![10, 11, 30, 31]);
}

#[test]
fn shards_with_nothing_end_the_listing() {
    let (items, next) = merge(
        &MergedCursor::start(2),
        vec![fetched(&[], false), fetched(&[], false)],
        3,
        |item: &u32| *item,
    );

    assert_eq!(items, Vec::<u32>::new());
    assert_eq!(next, None);
}
