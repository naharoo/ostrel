use std::sync::atomic::Ordering;
use std::time::Duration;

use ostrel_gateway_proto::identifiers::{CallId, Slot};

use super::ShardedBackend;
use crate::types::{
    Admission, AdmissionPeek, Confirmation, Fence, HoldState, NewCall, PlacedAdmission, Placement,
    QuotaReservation, QuotaTerms, ReservationRequestId, Reserved, SlotHold, SlotHoldCursor,
};
use crate::{BackendError, Result, ShardIndex, ShardableBackend};

/// How long a reservation of a quota holds it while the admission it was taken for has not confirmed it: as long
/// as the lease of an attempt, so that what a node that died between the two steps leaves behind is gone by the
/// time its calls would have been retried.
pub const RESERVATION_LEASE: Duration = Duration::from_secs(30);

/// How long the shard of a call refuses the admission of a call whose reservation was taken back while it held no
/// record of the call: far longer than any request that reserved may stall.
pub(super) const FENCE_RETENTION: Duration = Duration::from_secs(3_600);

/// How many of the confirmed places of a full quota a refused reservation asks the calls' shards about: the first
/// of them in the order of their call ids. The sweep gives back the rest.
const CONFIRMED_PLACES_PROBED: usize = 8;

/// How often an admission starts over because the call that held its key ended between its steps.
const PLACEMENT_ATTEMPTS: usize = 8;

enum Reservations<'q> {
    Held(Vec<&'q QuotaTerms>),
    Throttled(Admission),
}

impl<B: ShardableBackend> ShardedBackend<B> {
    /// The shard that enforces the quota whose key hashes to `key_hash`.
    pub fn shard_of_quota(&self, key_hash: &[u8; 32]) -> ShardIndex {
        self.map.shard_of(Slot::of_key_hash(key_hash))
    }

    /// How many reservations that lapsed without a confirmation, and whose call was never admitted, this router
    /// has taken back.
    pub fn reclaimed_reservations(&self) -> u64 {
        self.reclaimed.load(Ordering::SeqCst)
    }

    fn next_request(&self) -> ReservationRequestId {
        ReservationRequestId::new(
            &self.router.to_string(),
            self.requests.fetch_add(1, Ordering::SeqCst),
        )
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
        for _ in 0..PLACEMENT_ATTEMPTS {
            let request = self.next_request();
            let placement = match owner.peek_admission(&unquotaed).await? {
                AdmissionPeek::Answered(answer) => {
                    self.settle(&quotas, call_id, &request, &answer).await?;
                    return Ok(answer);
                }
                AdmissionPeek::KeyHeld(_) => Placement::Attaching,
                AdmissionPeek::Open => Placement::Reserved,
            };
            let held = match self
                .reserve_all(&quotas, call_id, &request, placement)
                .await?
            {
                Reservations::Held(held) => held,
                Reservations::Throttled(answer) => return Ok(answer),
            };
            match owner.admit_placed(unquotaed.clone(), placement).await {
                Ok(PlacedAdmission::Admitted(answer)) => {
                    self.settle(&quotas, call_id, &request, &answer).await?;
                    return Ok(answer);
                }
                Ok(PlacedAdmission::KeyFree) => {
                    self.give_up(&held, call_id, &request).await;
                }
                Err(error) => {
                    if !matches!(
                        error,
                        BackendError::Ambiguous { .. } | BackendError::Internal { .. }
                    ) {
                        self.give_up(&held, call_id, &request).await;
                    }
                    return Err(error);
                }
            }
        }
        Err(BackendError::Internal {
            source: format!(
                "the key of call {call_id} changed hands between every step of its admission"
            )
            .into(),
        })
    }

    /// Takes the places a call needs under its quotas: those of rate quotas, and those of concurrency quotas
    /// unless the call attaches to the call that holds its key. A quota with no room gives back what was taken.
    async fn reserve_all<'q>(
        &self,
        quotas: &'q [QuotaTerms],
        holder: CallId,
        request: &ReservationRequestId,
        placement: Placement,
    ) -> Result<Reservations<'q>> {
        let wanted = quotas.iter().filter(|quota| {
            matches!(quota, QuotaTerms::Rate { .. })
                || (placement == Placement::Reserved
                    && matches!(quota, QuotaTerms::Concurrency { .. }))
        });
        let mut held: Vec<&QuotaTerms> = Vec::with_capacity(quotas.len());
        for quota in wanted {
            let refused = match self.reserve_one(quota, holder, request).await {
                Ok(refused) => refused,
                Err(error) => {
                    held.push(quota);
                    self.give_up(&held, holder, request).await;
                    return Err(error);
                }
            };
            if let Some(retry_after) = refused {
                self.give_up(&held, holder, request).await;
                return Ok(Reservations::Throttled(Admission::Throttled {
                    quota: quota.name().to_owned(),
                    retry_after,
                }));
            }
            held.push(quota);
        }
        Ok(Reservations::Held(held))
    }

    /// Gives up the claim a request had on each of `held`; how many it could not give up, whose places lapse with
    /// their lease.
    async fn give_up(
        &self,
        held: &[&QuotaTerms],
        holder: CallId,
        request: &ReservationRequestId,
    ) -> usize {
        let mut left = 0;
        for quota in held {
            let key = quota.key_hash();
            let released = match self.at(self.shard_of_quota(&key)) {
                Ok(enforcing) => enforcing.release_quota(key, &holder, request).await.is_ok(),
                Err(_) => false,
            };
            left += usize::from(!released);
        }
        left
    }

    /// Takes the place of `holder` under `quota`, first freeing the places of calls that no longer hold them; how
    /// long until the quota has room, if it has none.
    async fn reserve_one(
        &self,
        quota: &QuotaTerms,
        holder: CallId,
        request: &ReservationRequestId,
    ) -> Result<Option<Duration>> {
        let key = quota.key_hash();
        let shard = self.shard_of_quota(&key);
        let enforcing = self.at(shard)?;
        loop {
            let reservation = QuotaReservation {
                terms: quota.clone(),
                holder,
                request: request.clone(),
                lease: RESERVATION_LEASE,
            };
            let (retry_after, confirmed, lapsed) =
                match enforcing.reserve_quota(reservation).await? {
                    Reserved::Taken => return Ok(None),
                    Reserved::Refused {
                        retry_after,
                        confirmed_holders,
                        lapsed_holders,
                    } => (retry_after, confirmed_holders, lapsed_holders),
                };
            let mut changed = false;
            for suspect in confirmed.into_iter().take(CONFIRMED_PLACES_PROBED) {
                if self.holds_slot(&suspect).await? == Some(false) {
                    changed |= enforcing.free_place(key, &suspect).await?;
                }
            }
            for suspect in lapsed {
                changed |= self.resolve_lapsed(shard, key, suspect).await?;
            }
            if !changed {
                return Ok(Some(retry_after));
            }
        }
    }

    /// Decides what a place whose lease has lapsed on the shard that enforces its quota comes to: the call it was
    /// taken for is looked for on its own shard, in one step that also refuses its admission if there is none. A
    /// call that lives keeps the place, which then lasts as long as the call; the place of a call that was never
    /// admitted, or that ended, is freed. Whether the place was freed.
    async fn resolve_lapsed(
        &self,
        enforcing: ShardIndex,
        key: [u8; 32],
        holder: CallId,
    ) -> Result<bool> {
        let enforcing = self.at(enforcing)?;
        match self
            .of_call(&holder)?
            .fence_admission(&holder, FENCE_RETENTION)
            .await?
        {
            Fence::Exists => {
                if self.holds_slot(&holder).await? == Some(false) {
                    return enforcing.free_place(key, &holder).await;
                }
                enforcing.confirm_quota(key, &holder).await?;
                Ok(false)
            }
            Fence::Fenced => {
                let freed = enforcing.free_place(key, &holder).await?;
                if freed {
                    self.reclaimed.fetch_add(1, Ordering::SeqCst);
                }
                Ok(freed)
            }
        }
    }

    /// Gives back, from up to `batch` holds the shards keep for calls of other shards, those of calls that are gone
    /// or ended, resuming each shard where the last sweep stopped; how many it gave back. A shard or a hold that
    /// cannot be reached is left for a later sweep and does not stop the others; the error is returned only when
    /// nothing was given back.
    pub(super) async fn sweep_slot_holds(&self, batch: u32) -> Result<u64> {
        let mut given_back = 0_u64;
        let mut failed = None;
        for (at, shard) in self.shards.iter().enumerate() {
            let left =
                u32::try_from(u64::from(batch).saturating_sub(given_back)).unwrap_or(u32::MAX);
            if left == 0 {
                break;
            }
            let after = self.hold_cursor(at);
            let holds = match shard.slot_holds(after, left).await {
                Ok(holds) => holds,
                Err(error) => {
                    failed.get_or_insert(error);
                    continue;
                }
            };
            let listed = holds.len();
            self.set_hold_cursor(
                at,
                holds
                    .last()
                    .filter(|_| listed >= usize::try_from(left).unwrap_or(usize::MAX))
                    .map(|last| SlotHoldCursor {
                        key_hash: last.key_hash,
                        holder: last.holder,
                    }),
            );
            let index = ShardIndex::new(u16::try_from(at).unwrap_or(u16::MAX));
            for hold in holds {
                match self.sweep_hold(index, shard, hold).await {
                    Ok(true) => given_back += 1,
                    Ok(false) => {}
                    Err(error) => {
                        failed.get_or_insert(error);
                    }
                }
            }
        }
        match failed {
            Some(error) if given_back == 0 => Err(error),
            Some(_) | None => Ok(given_back),
        }
    }

    async fn sweep_hold(&self, index: ShardIndex, shard: &B, hold: SlotHold) -> Result<bool> {
        match hold.state {
            HoldState::Reserved { lapsed: false } => Ok(false),
            HoldState::Reserved { lapsed: true } => {
                self.resolve_lapsed(index, hold.key_hash, hold.holder).await
            }
            HoldState::Confirmed => {
                if self.holds_slot(&hold.holder).await? == Some(false) {
                    return shard.free_place(hold.key_hash, &hold.holder).await;
                }
                Ok(false)
            }
        }
    }

    /// Whether the call exists and has not ended, which is when it holds its slots; nothing when its shard cannot
    /// be reached, as a sweep leaves such a place for later.
    async fn holds_slot(&self, call_id: &CallId) -> Result<Option<bool>> {
        match self.of_call(call_id)?.call_status(call_id).await {
            Ok(status) => Ok(Some(
                status.is_some_and(|status| !status.state.is_terminal()),
            )),
            Err(error) if error.proves_not_executed() => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Confirms what an admission that happened keeps, and gives back the slots of a call that took none: an
    /// attachment or a conflict consumes rate and no slot. A place that is gone while its call lives is an error:
    /// the call runs outside its quota.
    async fn settle(
        &self,
        quotas: &[QuotaTerms],
        holder: CallId,
        request: &ReservationRequestId,
        answer: &Admission,
    ) -> Result<()> {
        let holds_slots = matches!(answer, Admission::Admitted { .. });
        for quota in quotas {
            let key = quota.key_hash();
            let enforcing = self.at(self.shard_of_quota(&key))?;
            match quota {
                QuotaTerms::Concurrency { .. } if !holds_slots => {
                    enforcing.release_quota(key, &holder, request).await?;
                }
                QuotaTerms::Concurrency { name, .. } => {
                    if enforcing.confirm_quota(key, &holder).await? == Confirmation::Missing
                        && self.holds_slot(&holder).await? == Some(true)
                    {
                        return Err(BackendError::Internal {
                            source: format!(
                                "the place of call {holder} under quota {name} is gone while the call lives"
                            )
                            .into(),
                        });
                    }
                }
                QuotaTerms::Rate { .. } => {
                    enforcing.confirm_quota(key, &holder).await?;
                }
            }
        }
        Ok(())
    }
}
