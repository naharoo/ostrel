use std::num::NonZeroU32;

use crate::types::{Cursor, Page};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ShardCursor {
    Done,
    After { inner: Option<Cursor>, skip: u32 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MergedCursor(Vec<ShardCursor>);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the cursor is not one this listing gave")]
pub(crate) struct ForeignCursor;

impl MergedCursor {
    pub(crate) fn start(shards: usize) -> Self {
        let _ = shards;
        unimplemented!()
    }

    pub(crate) fn decode(cursor: &Cursor, shards: usize) -> Result<Self, ForeignCursor> {
        let _ = (cursor, shards);
        unimplemented!()
    }

    pub(crate) fn encode(&self) -> Cursor {
        unimplemented!()
    }

    pub(crate) fn shard(&self, index: usize) -> Option<&ShardCursor> {
        let _ = index;
        unimplemented!()
    }
}

impl ShardCursor {
    pub(crate) fn page(&self, limit: NonZeroU32) -> Option<Page> {
        let _ = limit;
        unimplemented!()
    }
}

pub(crate) struct Fetched<T> {
    pub(crate) items: Vec<T>,
    pub(crate) more: bool,
}

pub(crate) fn merge<T, K: Ord>(
    from: &MergedCursor,
    fetched: Vec<Option<Fetched<T>>>,
    limit: usize,
    key: impl Fn(&T) -> K,
) -> (Vec<T>, Option<MergedCursor>) {
    let _ = (from, fetched, limit, key);
    unimplemented!()
}

#[cfg(test)]
#[path = "listing_test.rs"]
mod listing_test;
