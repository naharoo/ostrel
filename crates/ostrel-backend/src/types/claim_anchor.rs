use ostrel_values::NodeId;

use crate::ShardIndex;

use super::{ClaimId, ExpiryKind};

/// A claim of a claim id that visits shards in rotation, by the step that made it: a claim id of invocations and one
/// of expired entries of a kind never answer for each other.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AnchoredClaim {
    Invocations(ClaimId),
    Expired(ExpiryKind, ClaimId),
}

impl AnchoredClaim {
    pub fn claim_id(&self) -> &ClaimId {
        match self {
            Self::Invocations(claim_id) | Self::Expired(_, claim_id) => claim_id,
        }
    }

    /// The text an adapter keys the anchor of the claim by.
    pub fn key(&self) -> String {
        match self {
            Self::Invocations(claim_id) => format!("invocations:{claim_id}"),
            Self::Expired(kind, claim_id) => format!("expired:{kind}:{claim_id}"),
        }
    }
}

/// Where the shard that anchors a claim id says its entries may be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaimAnchor {
    /// No send of the claim id is recorded.
    Absent,
    /// A send began and none finished: any shard may hold entries under the claim id.
    Open,
    /// The claim id was answered from this shard; no other holds entries under it.
    Held(ShardIndex),
}

/// Who made a mark of an anchor: the router that sends the claim. Only the owner of a mark settles it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnchorOwner(String);

impl AnchorOwner {
    pub fn of_router(router: &NodeId) -> Self {
        Self(router.to_string())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// What opening the anchor of a claim found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnchorOpening {
    /// The opener now owns the mark, and the shard said this of the claim before.
    Opened(ClaimAnchor),
    /// Another owner's send of the claim is on its way: nothing was changed.
    Occupied,
}
