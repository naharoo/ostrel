use std::collections::VecDeque;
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

const DONE: &str = "done";

impl MergedCursor {
    pub(crate) fn start(shards: usize) -> Self {
        Self(vec![ShardCursor::After { inner: None, skip: 0 }; shards])
    }

    pub(crate) fn decode(cursor: &Cursor, shards: usize) -> Result<Self, ForeignCursor> {
        let parts = cursor
            .as_str()
            .split(',')
            .map(ShardCursor::decode)
            .collect::<Result<Vec<_>, _>>()?;
        if parts.len() == shards {
            Ok(Self(parts))
        } else {
            Err(ForeignCursor)
        }
    }

    pub(crate) fn encode(&self) -> Cursor {
        let parts: Vec<String> = self.0.iter().map(ShardCursor::encode).collect();
        Cursor::try_from(parts.join(",")).unwrap_or_else(|_| unreachable!("a cursor of shards is never empty"))
    }

    pub(crate) fn shard(&self, index: usize) -> Option<&ShardCursor> {
        self.0.get(index)
    }
}

impl ShardCursor {
    pub(crate) fn page(&self, limit: NonZeroU32) -> Option<Page> {
        match self {
            Self::Done => None,
            Self::After { inner, skip } => Some(Page {
                after: inner.clone(),
                limit: limit.saturating_add(*skip),
            }),
        }
    }

    fn encode(&self) -> String {
        match self {
            Self::Done => DONE.to_owned(),
            Self::After { inner, skip } => {
                let hex: String = inner
                    .iter()
                    .flat_map(|cursor| cursor.as_str().bytes())
                    .map(|byte| format!("{byte:02x}"))
                    .collect();
                format!("{hex}.{skip}")
            }
        }
    }

    fn decode(text: &str) -> Result<Self, ForeignCursor> {
        if text == DONE {
            return Ok(Self::Done);
        }
        let (hex, skip) = text.split_once('.').ok_or(ForeignCursor)?;
        if skip.is_empty() || !skip.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(ForeignCursor);
        }
        let skip = skip.parse().map_err(|_| ForeignCursor)?;
        let inner = if hex.is_empty() {
            None
        } else {
            Some(Cursor::try_from(unhex(hex)?).map_err(|_| ForeignCursor)?)
        };
        Ok(Self::After { inner, skip })
    }
}

fn unhex(hex: &str) -> Result<String, ForeignCursor> {
    if hex.len() % 2 != 0 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(ForeignCursor);
    }
    let bytes = (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).map_err(|_| ForeignCursor))
        .collect::<Result<Vec<_>, _>>()?;
    String::from_utf8(bytes).map_err(|_| ForeignCursor)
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
    let mut lanes: Vec<Lane<T>> = fetched
        .into_iter()
        .zip(&from.0)
        .map(|(fetched, cursor)| Lane::of(fetched, cursor))
        .collect();
    let mut merged = Vec::new();
    while merged.len() < limit {
        let Some(shard) = next_shard(&lanes, &key) else {
            break;
        };
        if let Some(item) = lanes[shard].items.pop_front() {
            lanes[shard].taken += 1;
            merged.push(item);
        }
    }
    let shards: Vec<ShardCursor> = lanes.into_iter().map(Lane::cursor).collect();
    let next = shards
        .iter()
        .any(|shard| *shard != ShardCursor::Done)
        .then_some(MergedCursor(shards));
    (merged, next)
}

struct Lane<T> {
    from: ShardCursor,
    items: VecDeque<T>,
    more: bool,
    taken: u32,
}

impl<T> Lane<T> {
    fn of(fetched: Option<Fetched<T>>, from: &ShardCursor) -> Self {
        let skip = match from {
            ShardCursor::Done => 0,
            ShardCursor::After { skip, .. } => *skip as usize,
        };
        let (items, more) = fetched.map_or((VecDeque::new(), false), |fetched| {
            (fetched.items.into_iter().skip(skip).collect(), fetched.more)
        });
        Self {
            from: from.clone(),
            items,
            more,
            taken: 0,
        }
    }

    fn cursor(self) -> ShardCursor {
        match self.from {
            ShardCursor::Done => ShardCursor::Done,
            ShardCursor::After { inner, skip } => {
                if self.items.is_empty() && !self.more {
                    ShardCursor::Done
                } else {
                    ShardCursor::After {
                        inner,
                        skip: skip.saturating_add(self.taken),
                    }
                }
            }
        }
    }
}

/// The shard whose next item sorts first, or none when every shard is spent or one that holds more beyond its
/// page has nothing left in it to compare.
fn next_shard<T, K: Ord>(lanes: &[Lane<T>], key: &impl Fn(&T) -> K) -> Option<usize> {
    if lanes.iter().any(|lane| lane.items.is_empty() && lane.more) {
        return None;
    }
    lanes
        .iter()
        .enumerate()
        .filter_map(|(shard, lane)| lane.items.front().map(|item| (key(item), shard)))
        .min()
        .map(|(_, shard)| shard)
}

#[cfg(test)]
#[path = "listing_test.rs"]
mod listing_test;
