use std::num::NonZeroUsize;
use std::sync::Arc;
use std::time::Duration;

use ostrel_backend::types::Ts;

use super::*;
use crate::DekPlain;

const TTL: Duration = Duration::from_secs(10);

fn at(seconds: i64) -> Ts {
    Ts::try_from(seconds * 1_000_000).expect("after the epoch")
}

fn cache(entries: usize) -> DekCache {
    DekCache::new(NonZeroUsize::new(entries).expect("not zero"), TTL)
}

fn key(byte: u8) -> Arc<DekPlain> {
    Arc::new(DekPlain::from_bytes([byte; DekPlain::LEN]))
}

#[test]
fn an_inserted_key_is_found_and_an_unknown_id_is_not() {
    let mut cache = cache(2);
    cache.insert("d_1".to_owned(), key(1), at(0));

    assert_eq!(
        cache.get("d_1", at(0)).map(|k| *k.as_bytes()),
        Some([1; 32])
    );
    assert!(cache.get("d_2", at(0)).is_none());
}

#[test]
fn a_key_is_held_until_its_ttl_after_insertion_and_gone_at_the_ttl() {
    let mut cache = cache(2);
    cache.insert("d_1".to_owned(), key(1), at(0));

    assert!(cache.get("d_1", at(9)).is_some());
    assert!(
        cache.get("d_1", at(10)).is_none(),
        "a hit before the end does not extend the ttl"
    );
}

#[test]
fn an_expired_key_is_not_found_again_after_the_clock_is_read_earlier() {
    let mut cache = cache(2);
    cache.insert("d_1".to_owned(), key(1), at(0));

    assert!(cache.get("d_1", at(10)).is_none());
    assert!(
        cache.get("d_1", at(0)).is_none(),
        "an expired key is dropped"
    );
}

#[test]
fn a_full_cache_evicts_the_least_recently_used_key() {
    let mut cache = cache(2);
    cache.insert("d_1".to_owned(), key(1), at(0));
    cache.insert("d_2".to_owned(), key(2), at(1));
    assert!(
        cache.get("d_1", at(2)).is_some(),
        "d_1 is now the more recent"
    );

    cache.insert("d_3".to_owned(), key(3), at(3));

    assert!(cache.get("d_1", at(4)).is_some());
    assert!(cache.get("d_2", at(4)).is_none());
    assert!(cache.get("d_3", at(4)).is_some());
}

#[test]
fn a_cache_of_one_holds_only_the_latest_key() {
    let mut cache = cache(1);
    cache.insert("d_1".to_owned(), key(1), at(0));
    cache.insert("d_2".to_owned(), key(2), at(0));

    assert!(cache.get("d_1", at(0)).is_none());
    assert!(cache.get("d_2", at(0)).is_some());
}

#[test]
fn inserting_an_id_again_replaces_its_key_without_evicting_another() {
    let mut cache = cache(2);
    cache.insert("d_1".to_owned(), key(1), at(0));
    cache.insert("d_2".to_owned(), key(2), at(0));
    cache.insert("d_1".to_owned(), key(9), at(1));

    assert_eq!(
        cache.get("d_1", at(1)).map(|k| *k.as_bytes()),
        Some([9; 32])
    );
    assert!(cache.get("d_2", at(1)).is_some());
}

#[test]
fn an_insertion_drops_every_expired_key_before_it_counts_the_room() {
    let mut cache = cache(2);
    cache.insert("d_1".to_owned(), key(1), at(0));
    cache.insert("d_2".to_owned(), key(2), at(8));

    cache.insert("d_3".to_owned(), key(3), at(10));

    assert!(
        cache.get("d_2", at(10)).is_some(),
        "d_1 expired, so d_2 stays although the cache is of two"
    );
    assert!(cache.get("d_3", at(10)).is_some());
}

#[test]
fn an_evicted_key_is_dropped_so_that_it_is_cleared() {
    let mut cache = cache(1);
    let first = key(1);
    let weak = Arc::downgrade(&first);
    cache.insert("d_1".to_owned(), first, at(0));
    assert!(weak.upgrade().is_some(), "the cache holds it");

    cache.insert("d_2".to_owned(), key(2), at(0));

    assert!(weak.upgrade().is_none());
}

#[test]
fn an_expired_key_is_dropped_when_something_is_inserted() {
    let mut cache = cache(5);
    let first = key(1);
    let weak = Arc::downgrade(&first);
    cache.insert("d_1".to_owned(), first, at(0));

    cache.insert("d_2".to_owned(), key(2), at(10));

    assert!(weak.upgrade().is_none());
}

#[test]
fn an_expired_key_is_dropped_when_another_id_is_read() {
    let mut cache = cache(5);
    let first = key(1);
    let weak = Arc::downgrade(&first);
    cache.insert("d_1".to_owned(), first, at(0));
    cache.insert("d_2".to_owned(), key(2), at(5));

    assert!(cache.get("d_2", at(10)).is_some());

    assert!(weak.upgrade().is_none());
}

#[test]
fn an_eviction_pass_drops_the_keys_whose_ttl_has_passed_and_keeps_the_others() {
    let mut cache = cache(5);
    let old = key(1);
    let weak = Arc::downgrade(&old);
    cache.insert("d_1".to_owned(), old, at(0));
    cache.insert("d_2".to_owned(), key(2), at(1));

    cache.evict_expired(at(10));

    assert!(weak.upgrade().is_none());
    assert!(cache.get("d_2", at(10)).is_some(), "d_2 lives until 11");
    cache.evict_expired(at(11));
    assert!(cache.get("d_2", at(10)).is_none());
}

#[test]
fn a_key_inserted_again_expires_by_its_new_insertion_and_not_by_the_old_one() {
    let mut cache = cache(5);
    cache.insert("d_1".to_owned(), key(1), at(0));
    cache.insert("d_1".to_owned(), key(9), at(8));
    cache.insert("d_2".to_owned(), key(2), at(9));

    cache.evict_expired(at(10));

    assert_eq!(
        cache.get("d_1", at(10)).map(|k| *k.as_bytes()),
        Some([9; 32])
    );
}
