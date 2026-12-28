use std::collections::BTreeMap;

use ostrel_backend::types::{AnchoredClaim, ClaimAnchor};
use ostrel_values::Ts;

/// What this shard, as the anchor of claim ids, says of each: until when, and where its entries may be.
#[derive(Debug, Default)]
pub(crate) struct ClaimAnchorsState {
    marks: BTreeMap<AnchoredClaim, (ClaimAnchor, Ts)>,
}

impl ClaimAnchorsState {
    /// What the shard says of the claim at `now`; where it says nothing, marks it as begun until `ends_at`.
    pub(crate) fn open(&mut self, claim: &AnchoredClaim, ends_at: Ts, now: Ts) -> ClaimAnchor {
        self.marks.retain(|_, (_, ends)| *ends > now);
        if let Some((anchor, _)) = self.marks.get(claim) {
            return *anchor;
        }
        self.marks
            .insert(claim.clone(), (ClaimAnchor::Open, ends_at));
        ClaimAnchor::Absent
    }

    /// Replaces what the shard says of the claim; [`ClaimAnchor::Absent`] removes it.
    pub(crate) fn settle(&mut self, claim: &AnchoredClaim, to: ClaimAnchor, ends_at: Ts, now: Ts) {
        self.marks.retain(|_, (_, ends)| *ends > now);
        if to == ClaimAnchor::Absent {
            self.marks.remove(claim);
        } else {
            self.marks.insert(claim.clone(), (to, ends_at));
        }
    }
}

#[cfg(test)]
#[path = "claim_anchors_test.rs"]
mod claim_anchors_test;
