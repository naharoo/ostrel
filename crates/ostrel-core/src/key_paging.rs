//! Paging a list the Backend returns whole, by the key of its entries.
//!
//! The cursor is the key of the last entry of the page before, so an entry added or removed between two pages
//! moves no other entry across a page boundary. A key is never empty.

use ostrel_backend::types::{Cursor, Page, Paged};

/// The page of `entries` that follows `page.after`, in the order of their keys.
pub fn page_by_key<T>(mut entries: Vec<T>, key: impl Fn(&T) -> String, page: &Page) -> Paged<T> {
    entries.sort_by_key(&key);
    let after = page.after.as_ref().map(Cursor::as_str);
    let mut later: Vec<T> = entries
        .into_iter()
        .filter(|entry| after.is_none_or(|after| key(entry).as_str() > after))
        .collect();
    let limit = usize::try_from(page.limit.get()).unwrap_or(usize::MAX);
    let more = later.len() > limit;
    later.truncate(limit);
    let next = more
        .then(|| later.last().map(|last| Cursor::try_from(key(last))))
        .flatten()
        .and_then(Result::ok);
    Paged { items: later, next }
}

#[cfg(test)]
#[path = "key_paging_test.rs"]
mod key_paging_test;
