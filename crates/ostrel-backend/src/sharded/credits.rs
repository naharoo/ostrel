use std::collections::BTreeMap;
use std::num::NonZeroU32;

use ostrel_gateway_proto::identifiers::{CallId, GroupName, OpId, RegId};

use super::ShardedBackend;
use super::group_limits::{NO_ROOM, ROOM_ATTEMPTS};
use super::routes::slot_of_key;
use crate::types::{
    ClaimId, ClusterCounts, CreditDecision, CreditTaken, DispatchSpec, DispatchedClaim,
    GatedDispatch, GroupRoom, LocalClaim, Page, RegFilter,
};
use crate::{Backend, BackendError, Result, ShardIndex, ShardableBackend};

const REGISTRATIONS_PER_PAGE: u32 = 256;

impl<B: ShardableBackend> ShardedBackend<B> {
    /// The shard that keeps the credits of a registration: every claim for it counts there, whatever shard the
    /// claim lands on.
    pub fn shard_of_credits(&self, reg_id: &RegId) -> ShardIndex {
        self.map.shard_of(slot_of_key(&reg_id.to_string()))
    }

    /// `dispatch_and_claim` on the shard of the call, with the credit of the registration decided where its credits
    /// are kept: taken before the step, and given back when the step claims nothing. A call with a group limit is
    /// stepped under the lock of the limit, with the attempts of its op on the other shards counted.
    pub(super) async fn dispatch_and_claim_with_credit(
        &self,
        call: &CallId,
        d: DispatchSpec,
        claim: LocalClaim,
    ) -> Result<DispatchedClaim> {
        let owner = self.of_call(call)?;
        let keeper = self.shard_of_credits(&claim.reg_id);
        let owner_index = self.map.shard_of(call.slot());
        if self.only_shard() {
            return owner.dispatch_and_claim(call, d, claim).await;
        }
        let keeping = self.at(keeper)?;
        let (credit, took_it) = if keeper == owner_index {
            (None, false)
        } else {
            match keeping
                .take_credit(&claim.reg_id, &claim.session_id, &claim.claim_id)
                .await?
            {
                CreditTaken::Taken => (Some(CreditDecision::Granted), true),
                CreditTaken::Held => (Some(CreditDecision::Granted), false),
                CreditTaken::NoCredits | CreditTaken::RegistrationNotLive => {
                    (Some(CreditDecision::Exhausted), false)
                }
            }
        };
        let reg_id = claim.reg_id;
        let claim_id = claim.claim_id.clone();
        let answer = self
            .step_under_group_limit(owner_index, call, &d, &claim, credit)
            .await;
        let claimed = matches!(answer, Ok(DispatchedClaim::Claimed { .. }));
        let unknown = matches!(&answer, Err(error) if !error.proves_not_executed());
        if took_it && !claimed && !unknown {
            keeping.give_credit(&reg_id, &claim_id).await?;
        }
        answer
    }

    async fn step_under_group_limit(
        &self,
        owner_index: ShardIndex,
        call: &CallId,
        d: &DispatchSpec,
        claim: &LocalClaim,
        credit: Option<CreditDecision>,
    ) -> Result<DispatchedClaim> {
        let owner = self.at(owner_index)?;
        let (mut op, mut group) = match owner
            .dispatch_and_claim_gated(
                call,
                d.clone(),
                claim.clone(),
                credit,
                &GroupRoom::default(),
            )
            .await?
        {
            GatedDispatch::Answered(answer) => return Ok(*answer),
            GatedDispatch::Wanting { op, group } => (op, group),
        };
        for _ in 0..ROOM_ATTEMPTS {
            let (room, locked) = self
                .room_for(owner_index, &[(op.clone(), group.clone())])
                .await?;
            let answer = owner
                .dispatch_and_claim_gated(call, d.clone(), claim.clone(), credit, &room)
                .await;
            self.unlock_unless_unknown(&locked, &answer).await;
            match answer? {
                GatedDispatch::Answered(answer) => return Ok(*answer),
                GatedDispatch::Wanting {
                    op: wanted,
                    group: in_group,
                } => {
                    op = wanted;
                    group = in_group;
                }
            }
        }
        // The shard keeps asking, so the step is made once more under a room that names the op as having none: the
        // call is dispatched and not claimed, and the credit taken for it is given back.
        let no_room = GroupRoom::default().with_running_elsewhere(op, group, NO_ROOM);
        match owner
            .dispatch_and_claim_gated(call, d.clone(), claim.clone(), credit, &no_room)
            .await?
        {
            GatedDispatch::Answered(answer) => Ok(*answer),
            GatedDispatch::Wanting { .. } => Err(BackendError::Internal {
                source: format!(
                    "the shard of call {call} wanted room though it was told there was none"
                )
                .into(),
            }),
        }
    }

    /// Counts what a claim may take on a shard other than the one that keeps the credits of its registration
    /// against them before the claim starts. A keeper that cannot be reached refuses the claim, which has started
    /// nothing; the credits it does not use are given back by [`Self::settle_credits_of`].
    pub(super) async fn reserve_credits_of(
        &self,
        reg_id: &RegId,
        claim_id: &ClaimId,
        shard: ShardIndex,
        max: u32,
    ) -> Result<()> {
        let keeper = self.shard_of_credits(reg_id);
        if keeper == shard {
            return Ok(());
        }
        self.at(keeper)?.spend_credits(reg_id, claim_id, max).await
    }

    /// Keeps of what [`Self::reserve_credits_of`] counted only what the claim took. A keeper that cannot be reached
    /// leaves the whole reservation counted, until the registration renews and advertises its credits afresh.
    pub(super) async fn settle_credits_of(
        &self,
        reg_id: &RegId,
        claim_id: &ClaimId,
        shard: ShardIndex,
        taken: usize,
    ) {
        let keeper = self.shard_of_credits(reg_id);
        let Ok(keeping) = self.at(keeper) else { return };
        if keeper == shard {
            return;
        }
        let taken = u32::try_from(taken).unwrap_or(u32::MAX);
        let _unsettled = if taken == 0 {
            keeping.give_credit(reg_id, claim_id).await
        } else {
            keeping.settle_credits(reg_id, claim_id, taken).await
        };
    }

    /// The credits the live registrations have left, by op and group, each read where the credits of its
    /// registration are kept.
    pub(super) async fn free_credits_by_group(&self) -> Result<BTreeMap<(OpId, GroupName), u64>> {
        let mut by_keeper: BTreeMap<ShardIndex, Vec<(RegId, GroupName, Vec<OpId>)>> =
            BTreeMap::new();
        let mut after = None;
        loop {
            let page = Page {
                after: after.take(),
                limit: NonZeroU32::MIN.saturating_add(REGISTRATIONS_PER_PAGE - 1),
            };
            let listed = self.registrations(RegFilter::default(), page).await?;
            for info in listed.items {
                let registration = info.registration;
                by_keeper
                    .entry(self.shard_of_credits(&registration.reg_id))
                    .or_default()
                    .push((registration.reg_id, registration.group, registration.ops));
            }
            match listed.next {
                Some(next) => after = Some(next),
                None => break,
            }
        }
        let mut free: BTreeMap<(OpId, GroupName), u64> = BTreeMap::new();
        for (keeper, registrations) in by_keeper {
            let ids: Vec<RegId> = registrations.iter().map(|(id, _, _)| *id).collect();
            let credits = self.at(keeper)?.free_credits(&ids).await?;
            for ((_, group, ops), credit) in registrations.into_iter().zip(credits) {
                for op in ops {
                    *free.entry((op, group.clone())).or_default() += u64::from(credit);
                }
            }
        }
        Ok(free)
    }

    /// The counts of every shard, with the credits read from the shards that keep them.
    pub(super) async fn counts_with_credits(
        &self,
        mut counts: ClusterCounts,
    ) -> Result<ClusterCounts> {
        let live = self.free_credits_by_group().await?;
        counts.free_credits = counts
            .registrations
            .keys()
            .map(|key| (key.clone(), live.get(key).copied().unwrap_or(0)))
            .collect();
        Ok(counts)
    }
}
