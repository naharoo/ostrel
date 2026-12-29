use std::collections::BTreeMap;

use ostrel_backend::types::{AnchorOpening, AnchorOwner, AnchoredClaim, ClaimAnchor};
use ostrel_values::Ts;

/// What this shard, as the anchor of claim ids, says of each: where its entries may be, until when, and which
/// send holds the mark until when.
#[derive(Debug, Default)]
pub(crate) struct ClaimAnchorsState {
    marks: BTreeMap<AnchoredClaim, Mark>,
}

#[derive(Debug)]
struct Mark {
    anchor: ClaimAnchor,
    held: Option<Held>,
    ends_at: Ts,
}

#[derive(Debug)]
struct Held {
    by: AnchorOwner,
    lease_ends_at: Ts,
}

impl ClaimAnchorsState {
    /// Gives the mark of the claim to `owner` as [`ClaimAnchor::Open`], answering what the shard said of the claim
    /// before, unless another owner holds it within its lease: then nothing changes.
    pub(crate) fn open(
        &mut self,
        claim: &AnchoredClaim,
        owner: &AnchorOwner,
        lease_ends_at: Ts,
        ends_at: Ts,
        now: Ts,
    ) -> AnchorOpening {
        self.marks.retain(|_, mark| mark.ends_at > now);
        let before = match self.marks.get(claim) {
            Some(Mark {
                held: Some(held), ..
            }) if held.by != *owner && held.lease_ends_at > now => return AnchorOpening::Occupied,
            Some(mark) => mark.anchor,
            None => ClaimAnchor::Absent,
        };
        self.marks.insert(
            claim.clone(),
            Mark {
                anchor: ClaimAnchor::Open,
                held: Some(Held {
                    by: owner.clone(),
                    lease_ends_at,
                }),
                ends_at,
            },
        );
        AnchorOpening::Opened(before)
    }

    /// Ends the send of `owner`: the mark says `to` from now on, [`ClaimAnchor::Absent`] removes it. A mark that
    /// `owner` does not hold is left as it is.
    pub(crate) fn settle(
        &mut self,
        claim: &AnchoredClaim,
        owner: &AnchorOwner,
        to: ClaimAnchor,
        ends_at: Ts,
        now: Ts,
    ) {
        self.marks.retain(|_, mark| mark.ends_at > now);
        let holds = self
            .marks
            .get(claim)
            .is_some_and(|mark| mark.held.as_ref().is_some_and(|held| held.by == *owner));
        if !holds {
            return;
        }
        if to == ClaimAnchor::Absent {
            self.marks.remove(claim);
        } else {
            self.marks.insert(
                claim.clone(),
                Mark {
                    anchor: to,
                    held: None,
                    ends_at,
                },
            );
        }
    }
}

#[cfg(test)]
#[path = "claim_anchors_test.rs"]
mod claim_anchors_test;
