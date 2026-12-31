use super::VerifiedCache;
use crate::test_support::at;

const NOW: u64 = 1_800_000_000;

fn kept_until(seconds: u64) -> std::time::SystemTime {
    at(NOW + seconds)
}

#[test]
fn a_token_kept_is_returned_until_it_expires_and_not_from_the_instant_it_does() {
    let cache = VerifiedCache::new(4);
    cache.insert("a", 1, 7, kept_until(60), at(NOW));

    assert_eq!(cache.get("a", 7, at(NOW + 59)), Some(1));
    assert_eq!(cache.get("a", 7, kept_until(60)), None);
    assert!(
        cache.is_empty(),
        "an expired entry is dropped when it is found out"
    );
}

#[test]
fn a_token_that_expired_already_is_not_kept() {
    let cache = VerifiedCache::new(4);
    cache.insert("a", 1, 7, at(NOW), at(NOW));

    assert!(cache.is_empty());
}

#[test]
fn an_entry_verified_under_other_keys_than_the_ones_held_is_dropped() {
    let cache = VerifiedCache::new(4);
    cache.insert("a", 1, 7, kept_until(60), at(NOW));

    assert_eq!(cache.get("a", 8, at(NOW)), None);
    assert!(cache.is_empty());
}

#[test]
fn a_full_cache_drops_the_entry_used_least_recently() {
    let cache = VerifiedCache::new(2);
    cache.insert("a", 1, 7, kept_until(60), at(NOW));
    cache.insert("b", 2, 7, kept_until(60), at(NOW));
    assert_eq!(cache.get("a", 7, at(NOW)), Some(1));

    cache.insert("c", 3, 7, kept_until(60), at(NOW));

    assert_eq!(
        (
            cache.len(),
            cache.get("a", 7, at(NOW)),
            cache.get("b", 7, at(NOW)),
            cache.get("c", 7, at(NOW))
        ),
        (2, Some(1), None, Some(3))
    );
}

#[test]
fn a_cache_of_no_entries_keeps_none() {
    let cache = VerifiedCache::new(0);
    cache.insert("a", 1, 7, kept_until(60), at(NOW));

    assert_eq!(cache.get("a", 7, at(NOW)), None);
}
