use std::sync::atomic::Ordering;
use std::time::Duration;

use ostrel_gateway_proto::identifiers::{CallId, Slot};

use super::ShardedBackend;
use crate::types::{Admission, AdmissionPeek, NewCall, QuotaReservation, QuotaTerms, Reserved};
use crate::{Backend, Result, ShardIndex};

/// How long a reservation of a quota holds it while the admission it was taken for has not confirmed it: as long
/// as the lease of an attempt, so that what a node that died between the two steps leaves behind is gone by the
/// time its calls would have been retried.
pub const RESERVATION_LEASE: Duration = Duration::from_secs(30);

impl<B: Backend> ShardedBackend<B> {
    /// The shard that enforces the quota whose key hashes to `key_hash`.
    pub fn shard_of_quota(&self, key_hash: &[u8; 32]) -> ShardIndex {
        self.map.shard_of(Slot::of_key_hash(key_hash))
    }

    /// How many reservations that lapsed without a confirmation, and whose call was never admitted, this router
    /// has taken back.
    pub fn reclaimed_reservations(&self) -> u64 {
        self.reclaimed.load(Ordering::SeqCst)
    }

    /// Admits a call whose quotas are enforced on the shards of their keys: a place under each quota is reserved
    /// there, the shard of the call admits the call without its quotas, and the places are confirmed or given
    /// back by what that admission came to.
    pub(super) async fn admit_under_quotas(
        &self,
        call: NewCall,
        quotas: Vec<QuotaTerms>,
    ) -> Result<Admission> {
        let call_id = call.call_id;
        let owner = self.of_call(&call_id)?;
        let mut unquotaed = call;
        unquotaed.quotas = Vec::new();
        let on_a_live_key = match owner.peek_admission(&unquotaed).await? {
            AdmissionPeek::Answered(answer) => {
                self.settle(&quotas, call_id, &answer).await?;
                return Ok(answer);
            }
            AdmissionPeek::KeyHeld(_) => true,
            AdmissionPeek::Open => false,
        };
        let rates = quotas
            .iter()
            .filter(|quota| matches!(quota, QuotaTerms::Rate { .. }));
        let slots = quotas
            .iter()
            .filter(|quota| matches!(quota, QuotaTerms::Concurrency { .. }))
            .filter(|_| !on_a_live_key);
        let mut held: Vec<&QuotaTerms> = Vec::with_capacity(quotas.len());
        for quota in rates.chain(slots) {
            if let Some(retry_after) = self.reserve_one(quota, call_id).await? {
                for taken in held {
                    self.at(self.shard_of_quota(&taken.key_hash()))?
                        .release_quota(taken.key_hash(), &call_id)
                        .await?;
                }
                return Ok(Admission::Throttled {
                    quota: quota.name().to_owned(),
                    retry_after,
                });
            }
            held.push(quota);
        }
        let answer = owner.admit(unquotaed).await?;
        self.settle(&quotas, call_id, &answer).await?;
        Ok(answer)
    }

    /// Takes the place of `holder` under `quota`, first freeing the places of calls that no longer hold them; how
    /// long until the quota has room, if it has none.
    async fn reserve_one(&self, quota: &QuotaTerms, holder: CallId) -> Result<Option<Duration>> {
        let key = quota.key_hash();
        let enforcing = self.at(self.shard_of_quota(&key))?;
        loop {
            let reservation = QuotaReservation {
                terms: quota.clone(),
                holder,
                lease: RESERVATION_LEASE,
            };
            let (retry_after, confirmed, lapsed) = match enforcing.reserve_quota(reservation).await?
            {
                Reserved::Taken => return Ok(None),
                Reserved::Refused {
                    retry_after,
                    confirmed_holders,
                    lapsed_holders,
                } => (retry_after, confirmed_holders, lapsed_holders),
            };
            let mut changed = false;
            for suspect in confirmed {
                if !self.holds_slot(&suspect).await? {
                    enforcing.release_quota(key, &suspect).await?;
                    changed = true;
                }
            }
            for suspect in lapsed {
                if self.holds_slot(&suspect).await? {
                    enforcing.confirm_quota(key, &suspect).await?;
                } else {
                    if enforcing.release_quota(key, &suspect).await? {
                        self.reclaimed.fetch_add(1, Ordering::SeqCst);
                    }
                    changed = true;
                }
            }
            if !changed {
                return Ok(Some(retry_after));
            }
        }
    }

    /// Gives back, from up to `batch` holds the shards keep for calls of other shards, those of calls that are gone
    /// or ended; how many it gave back. A reservation whose call never was is the one this router counts as taken
    /// back.
    pub(super) async fn sweep_slot_holds(&self, batch: u32) -> Result<u64> {
        let mut given_back = 0_u64;
        for shard in &self.shards {
            let left = u64::from(batch).saturating_sub(given_back);
            if left == 0 {
                break;
            }
            for hold in shard
                .slot_holds(u32::try_from(left).unwrap_or(u32::MAX))
                .await?
            {
                if self.holds_slot(&hold.holder).await? {
                    continue;
                }
                if shard.release_quota(hold.key_hash, &hold.holder).await? {
                    given_back += 1;
                    if !hold.confirmed {
                        self.reclaimed.fetch_add(1, Ordering::SeqCst);
                    }
                }
            }
        }
        Ok(given_back)
    }

    /// Whether the call exists and has not ended, which is when it holds its slots.
    async fn holds_slot(&self, call_id: &CallId) -> Result<bool> {
        Ok(self
            .of_call(call_id)?
            .call_status(call_id)
            .await?
            .is_some_and(|status| !status.state.is_terminal()))
    }

    /// Confirms what an admission that happened keeps, and gives back the slots of a call that took none: an
    /// attachment or a conflict consumes rate and no slot.
    async fn settle(&self, quotas: &[QuotaTerms], holder: CallId, answer: &Admission) -> Result<()> {
        let holds_slots = matches!(answer, Admission::Admitted { .. });
        for quota in quotas {
            let key = quota.key_hash();
            let enforcing = self.at(self.shard_of_quota(&key))?;
            match quota {
                QuotaTerms::Concurrency { .. } if !holds_slots => {
                    enforcing.release_quota(key, &holder).await?;
                }
                QuotaTerms::Concurrency { .. } | QuotaTerms::Rate { .. } => {
                    enforcing.confirm_quota(key, &holder).await?;
                }
            }
        }
        Ok(())
    }
}
