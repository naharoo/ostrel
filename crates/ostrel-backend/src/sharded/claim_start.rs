use crate::types::ClaimId;
use crate::{ShardCount, ShardIndex};

pub(crate) fn start_shard(claim_id: &ClaimId, shards: ShardCount) -> ShardIndex {
    let _ = (claim_id, shards);
    unimplemented!()
}

#[cfg(test)]
#[path = "claim_start_test.rs"]
mod claim_start_test;
