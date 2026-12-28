use std::collections::BTreeSet;
use std::time::Duration;

use crate::types::{AnchorOpening, AnchorOwner, AnchoredClaim, ClaimAnchor, ClaimId};
use crate::{BackendError, CLAIM_REPLAY_WINDOW, Result, ShardIndex, ShardableBackend};

use super::ShardedBackend;
use super::claim_start::start_shard;

/// How long the shard that anchors a claim id keeps its mark: longer than the claim is replayable, because the mark
/// is made before the claim is.
pub(super) const CLAIM_ANCHOR_RETENTION: Duration = CLAIM_REPLAY_WINDOW.saturating_mul(2);

/// How long a send holds the mark of its claim id before another owner's send may take it over: longer than a send
/// takes, so that a send that never settled blocks a resend for no longer than this.
pub(super) const CLAIM_ANCHOR_LEASE: Duration = Duration::from_secs(30);

/// The shards that may hold entries under a claim id, and so must answer before a claim of that id goes on.
#[derive(Debug, Default)]
pub(super) struct Suspects {
    shards: BTreeSet<ShardIndex>,
}

impl Suspects {
    pub(super) fn of(anchor: ClaimAnchor, every: impl Iterator<Item = ShardIndex>) -> Self {
        let shards = match anchor {
            ClaimAnchor::Absent => BTreeSet::new(),
            ClaimAnchor::Open => every.collect(),
            ClaimAnchor::Held(shard) => BTreeSet::from([shard]),
        };
        Self { shards }
    }

    pub(super) fn with(mut self, shard: Option<ShardIndex>) -> Self {
        self.shards.extend(shard);
        self
    }

    pub(super) fn include(&self, shard: ShardIndex) -> bool {
        self.shards.contains(&shard)
    }

    /// How many shards of `order`, from its start, are to be asked: through the last that may hold entries.
    pub(super) fn asked_of(&self, order: &[ShardIndex]) -> usize {
        order
            .iter()
            .rposition(|shard| self.shards.contains(shard))
            .map_or(0, |last| last + 1)
    }
}

impl<B: ShardableBackend> ShardedBackend<B> {
    /// The shard that anchors the claim id: the first the claim visits.
    pub fn anchor_of(&self, claim_id: &ClaimId) -> ShardIndex {
        start_shard(claim_id, self.map.shard_count())
    }

    /// What the anchor shard says of the claim, marking it begun where it says nothing. A shard that gives no
    /// definite answer refuses the claim: its entries may be on any shard.
    pub(super) async fn open_anchor(&self, claim: &AnchoredClaim) -> Result<ClaimAnchor> {
        let opening = self
            .at(self.anchor_of(claim.claim_id()))?
            .open_claim_anchor(
                claim,
                &AnchorOwner::of_router(&self.router),
                CLAIM_ANCHOR_LEASE,
                CLAIM_ANCHOR_RETENTION,
            )
            .await?;
        match opening {
            AnchorOpening::Opened(anchor) => Ok(anchor),
            AnchorOpening::Occupied => Err(BackendError::NotExecuted {
                source: "another send of the claim id is on its way".into(),
            }),
        }
    }

    /// Ends this router's send of the claim and records where its entries are. A mark that cannot be settled stays
    /// open and held by this router until its lease has passed, which only keeps another router's send of the
    /// claim id away meanwhile and makes a claim sent again after it ask every shard: it is refused while one
    /// gives no answer, and never started on a second shard.
    pub(super) async fn settle_anchor(&self, claim: &AnchoredClaim, to: ClaimAnchor) {
        let settled = match self.at(self.anchor_of(claim.claim_id())) {
            Ok(shard) => {
                shard
                    .settle_claim_anchor(
                        claim,
                        &AnchorOwner::of_router(&self.router),
                        to,
                        CLAIM_ANCHOR_RETENTION,
                    )
                    .await
            }
            Err(error) => Err(error),
        };
        match settled {
            Ok(()) | Err(_) => {}
        }
    }

    /// Settles the anchor of a claim that ended in `error`: when the error proves nothing was executed, no shard
    /// holds entries under the claim id and the mark is removed; otherwise any shard may hold them and the mark is
    /// left open for whoever sends the claim next.
    pub(super) async fn settle_anchor_after(&self, claim: &AnchoredClaim, error: &BackendError) {
        let to = if error.proves_not_executed() {
            ClaimAnchor::Absent
        } else {
            ClaimAnchor::Open
        };
        self.settle_anchor(claim, to).await;
    }
}
