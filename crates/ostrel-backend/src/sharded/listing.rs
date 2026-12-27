use std::collections::VecDeque;

pub(crate) struct Fetched<T> {
    pub(crate) items: Vec<T>,
    pub(crate) more: bool,
}

pub(crate) struct Merged<T> {
    pub(crate) items: Vec<T>,
    pub(crate) more: bool,
}

pub(crate) fn merge<T, K: Ord>(
    fetched: Vec<Fetched<T>>,
    limit: usize,
    key: impl Fn(&T) -> K,
) -> Merged<T> {
    let _ = (fetched, limit, key);
    unimplemented!()
}

#[cfg(test)]
#[path = "listing_test.rs"]
mod listing_test;
