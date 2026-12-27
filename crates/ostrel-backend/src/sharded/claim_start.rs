use sha2::{Digest, Sha256};

use crate::types::ClaimId;
use crate::{ShardCount, ShardIndex};

pub(crate) fn start_shard(claim_id: &ClaimId, shards: ShardCount) -> ShardIndex {
    let digest = Sha256::digest(claim_id.as_str().as_bytes());
    let mut head = [0_u8; 8];
    head.copy_from_slice(&digest[..8]);
    let index = u64::from_be_bytes(head) % u64::from(shards.get());
    ShardIndex::new(u16::try_from(index).unwrap_or_default())
}

#[cfg(test)]
#[path = "claim_start_test.rs"]
mod claim_start_test;
