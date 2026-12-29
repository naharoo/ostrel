use crate::types::ClusterCounts;

pub(crate) fn merge_counts(per_shard: Vec<ClusterCounts>) -> ClusterCounts {
    let mut merged = ClusterCounts::default();
    for counts in per_shard {
        for (op, calls) in counts.calls_in_flight {
            *merged.calls_in_flight.entry(op).or_default() += calls;
        }
        for (queue, depth) in counts.queue_depth {
            *merged.queue_depth.entry(queue).or_default() += depth;
        }
        for (key, held) in counts.registrations {
            let seen = merged.registrations.entry(key).or_default();
            *seen = (*seen).max(held);
        }
        for (key, free) in counts.free_credits {
            merged
                .free_credits
                .entry(key)
                .and_modify(|fewest| *fewest = (*fewest).min(free))
                .or_insert(free);
        }
    }
    merged
}

#[cfg(test)]
#[path = "counts_test.rs"]
mod counts_test;
