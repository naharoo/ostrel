use std::num::NonZeroU32;

use ostrel_backend::types::{Cursor, Page};

use super::*;

fn page(after: Option<&str>, limit: u32) -> Page {
    Page {
        after: after.map(|key| Cursor::try_from(key).unwrap()),
        limit: NonZeroU32::new(limit).unwrap(),
    }
}

fn keys(paged: &Paged<String>) -> Vec<&str> {
    paged.items.iter().map(String::as_str).collect()
}

fn next(paged: &Paged<String>) -> Option<String> {
    paged.next.as_ref().map(ToString::to_string)
}

fn entries(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

#[test]
fn a_page_holds_the_first_keys_in_key_order_whatever_order_the_entries_come_in() {
    let paged = page_by_key(entries(&["c", "a", "d", "b"]), Clone::clone, &page(None, 2));

    assert_eq!(keys(&paged), ["a", "b"]);
    assert_eq!(next(&paged), Some("b".to_owned()));
}

#[test]
fn the_page_after_a_cursor_starts_at_the_first_key_past_it() {
    let paged = page_by_key(
        entries(&["a", "b", "c", "d"]),
        Clone::clone,
        &page(Some("b"), 2),
    );

    assert_eq!(keys(&paged), ["c", "d"]);
    assert_eq!(next(&paged), None);
}

#[test]
fn a_page_that_ends_exactly_at_the_last_entry_has_no_next() {
    let paged = page_by_key(entries(&["a", "b"]), Clone::clone, &page(None, 2));

    assert_eq!(keys(&paged), ["a", "b"]);
    assert_eq!(next(&paged), None);
}

#[test]
fn one_more_entry_than_the_limit_gives_a_next() {
    let paged = page_by_key(entries(&["a", "b", "c"]), Clone::clone, &page(None, 2));

    assert_eq!(keys(&paged), ["a", "b"]);
    assert_eq!(next(&paged), Some("b".to_owned()));
}

#[test]
fn a_cursor_past_the_last_key_gives_an_empty_last_page() {
    let paged = page_by_key(entries(&["a", "b"]), Clone::clone, &page(Some("z"), 2));

    assert_eq!(keys(&paged), Vec::<&str>::new());
    assert_eq!(next(&paged), None);
}

#[test]
fn an_entry_added_or_removed_between_two_pages_neither_repeats_nor_skips_one() {
    let first = page_by_key(entries(&["b", "d", "f", "h"]), Clone::clone, &page(None, 2));
    assert_eq!(keys(&first), ["b", "d"]);
    let cursor = next(&first).unwrap();

    // `d`, the key the cursor names, goes; `a` joins before the cursor, `e` and `g` after it.
    let second = page_by_key(
        entries(&["a", "b", "e", "f", "g", "h"]),
        Clone::clone,
        &page(Some(&cursor), 2),
    );

    assert_eq!(keys(&second), ["e", "f"]);
    let third = page_by_key(
        entries(&["a", "b", "e", "f", "g", "h"]),
        Clone::clone,
        &page(next(&second).as_deref(), 2),
    );
    assert_eq!(keys(&third), ["g", "h"]);
    assert_eq!(next(&third), None);
}
