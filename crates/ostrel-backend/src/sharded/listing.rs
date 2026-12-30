use std::collections::VecDeque;

use crate::types::Cursor;
use crate::{BackendError, Result, ShardIndex};

const SKIPPED_MARK: char = '+';

pub(crate) struct Fetched<T> {
    pub(crate) items: Vec<T>,
    pub(crate) more: bool,
}

pub(crate) struct Merged<T> {
    pub(crate) items: Vec<T>,
    pub(crate) more: bool,
}

pub(crate) struct Answered<T> {
    pub(crate) fetched: Vec<Fetched<T>>,
    pub(crate) unanswered: Vec<ShardIndex>,
}

pub(crate) fn answered<T>(
    answers: Vec<Result<Fetched<T>, BackendError>>,
    home: ShardIndex,
) -> Result<Answered<T>> {
    let mut fetched = Vec::with_capacity(answers.len());
    let mut unanswered = Vec::new();
    for (index, answer) in (0_u16..).zip(answers) {
        match answer {
            Ok(shard) => fetched.push(shard),
            Err(BackendError::NotExecuted { .. } | BackendError::Ambiguous { .. })
                if ShardIndex::new(index) != home =>
            {
                unanswered.push(ShardIndex::new(index));
            }
            Err(error) => return Err(error),
        }
    }
    Ok(Answered {
        fetched,
        unanswered,
    })
}

/// Where a listing resumes: the cursor the shards are asked with, and the shards an earlier page did not get an
/// answer from, which the listing keeps missing the calls of.
pub(crate) struct Resumed {
    pub(crate) after: Option<Cursor>,
    pub(crate) skipped: Vec<ShardIndex>,
}

/// Reads what `cursor_of` wrote. A cursor that does not read as a call id, then `+`, then shard indexes of this
/// deployment is refused, as a shard refuses a cursor it did not write.
pub(crate) fn resumed(after: Option<Cursor>, shard_count: usize) -> Result<Resumed> {
    let Some(cursor) = after else {
        return Ok(Resumed {
            after: None,
            skipped: Vec::new(),
        });
    };
    let Some((call, shards)) = cursor.as_str().split_once(SKIPPED_MARK) else {
        return Ok(Resumed {
            after: Some(cursor),
            skipped: Vec::new(),
        });
    };
    let invalid = || BackendError::Invalid {
        detail: format!("the cursor {cursor} does not name shards of this deployment"),
    };
    let skipped = shards
        .split(',')
        .map(|shard| {
            shard
                .parse::<u16>()
                .ok()
                .filter(|index| usize::from(*index) < shard_count)
                .map(ShardIndex::new)
                .ok_or_else(invalid)
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Resumed {
        after: Some(Cursor::try_from(call).map_err(|_empty| invalid())?),
        skipped,
    })
}

/// The cursor after the call `last`, which also names the shards a listing has missed so far.
pub(crate) fn cursor_of(last: &str, skipped: &[ShardIndex]) -> Result<Cursor> {
    let shards: Vec<String> = skipped.iter().map(ToString::to_string).collect();
    let text = if shards.is_empty() {
        last.to_owned()
    } else {
        format!("{last}{SKIPPED_MARK}{}", shards.join(","))
    };
    Cursor::try_from(text).map_err(|error| BackendError::Internal {
        source: error.into(),
    })
}

pub(crate) fn merge<T, K: Ord>(
    fetched: Vec<Fetched<T>>,
    limit: usize,
    key: impl Fn(&T) -> K,
) -> Merged<T> {
    let mut lanes: Vec<(VecDeque<T>, bool)> = fetched
        .into_iter()
        .map(|lane| (lane.items.into(), lane.more))
        .collect();
    let mut items = Vec::new();
    while items.len() < limit {
        let Some(shard) = lanes
            .iter()
            .enumerate()
            .filter_map(|(shard, (lane, _))| lane.front().map(|item| (key(item), shard)))
            .min()
            .map(|(_, shard)| shard)
        else {
            break;
        };
        if let Some(item) = lanes.get_mut(shard).and_then(|(lane, _)| lane.pop_front()) {
            items.push(item);
        }
    }
    let more = lanes.iter().any(|(lane, more)| !lane.is_empty() || *more);
    Merged { items, more }
}

#[cfg(test)]
#[path = "listing_test.rs"]
mod listing_test;
