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
