use crate::types::ClusterCounts;

pub(crate) fn merge_counts(per_shard: Vec<ClusterCounts>) -> ClusterCounts {
    let _ = per_shard;
    unimplemented!()
}

#[cfg(test)]
#[path = "counts_test.rs"]
mod counts_test;
