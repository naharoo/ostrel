//! The steps that make a [`RedisBackend`] one shard of a sharded Backend: each is one script, so each is one atomic
//! step of the shard, and each reads the time of the shard it runs on.

use std::collections::BTreeSet;
use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_backend::types::{
    AdmissionPeek, AnchorOpening, AnchorOwner, AnchoredClaim, ClaimAnchor, ClaimId, ClaimRequest,
    Claimed, ClosureOwner, Confirmation, ContractDeletion, CreditDecision, CreditTaken,
    DispatchSpec, Expired, ExpiryKind, Fence, GatedClaim, GatedDispatch, GroupRoom, HoldState,
    LiveCallLook, LocalClaim, NewCall, OpsClosing, PlacedAdmission, Placement, QuotaReservation,
    QuotaTerms, ReservationRequestId, Reserved, Seq, SessionId, SlotHold, SlotHoldCursor,
};
use ostrel_backend::{BackendError, Result, ShardIndex, ShardableBackend};
use ostrel_gateway_proto::identifiers::{CallId, ContractPackage, GroupName, OpId, RegId};
use redis::Value;

use crate::admission::Admitting;
use crate::backend::RedisBackend;
use crate::claim::Claiming;
use crate::dedup::hex;
use crate::dispatch_claim::DispatchClaiming;
use crate::expiry::ExpiryClaim;
use crate::reply::Fields;
use crate::scripts::{ScriptArgs, ScriptName};
use crate::ttl::ttl;

fn unusable(what: &str) -> BackendError {
    BackendError::Invalid {
        detail: format!(
            "the {what} is unusable: it ends beyond the times the Backend holds exactly"
        ),
    }
}

fn unhex(text: &str, fields: &Fields) -> Result<[u8; 32]> {
    let invalid = || fields.unexpected_word("the hex of a quota key", text);
    if text.len() != 64 {
        return Err(invalid());
    }
    let mut hash = [0_u8; 32];
    for (byte, pair) in hash.iter_mut().zip(text.as_bytes().chunks(2)) {
        let pair = std::str::from_utf8(pair).map_err(|_not_text| invalid())?;
        *byte = u8::from_str_radix(pair, 16).map_err(|_not_hex| invalid())?;
    }
    Ok(hash)
}

impl RedisBackend {
    async fn step(&self, script: ScriptName, args: ScriptArgs) -> Result<Fields> {
        Fields::new(script, self.run(script, &args).await?)
    }

    async fn acknowledged(&self, script: ScriptName, args: ScriptArgs) -> Result<()> {
        let mut reply = self.step(script, args).await?;
        let tag = reply.text()?;
        if tag != "ok" {
            return Err(reply.unknown_tag(&tag));
        }
        reply.finish()
    }

    async fn admitted_as<'c>(&self, c: &'c NewCall, mode: &str) -> Result<(Admitting<'c>, Value)> {
        let admitting = Admitting::new(c)?;
        let reply = self
            .run(ScriptName::Admit, &admitting.args_in(mode))
            .await?;
        Ok((admitting, reply))
    }
}

#[async_trait::async_trait]
impl ShardableBackend for RedisBackend {
    async fn reserve_quota(&self, r: QuotaReservation) -> Result<Reserved> {
        let (kind, name, key, first, second) = match &r.terms {
            QuotaTerms::Rate { terms, .. } => (
                "rate",
                r.terms.name().to_owned(),
                hex(&r.terms.key_hash()),
                terms.interval_micros(),
                terms.tolerance_micros(),
            ),
            QuotaTerms::Concurrency { max_in_flight, .. } => (
                "slots",
                r.terms.name().to_owned(),
                hex(&r.terms.key_hash()),
                i64::from(max_in_flight.get()),
                0,
            ),
        };
        let lease = ttl(r.lease)?;
        let args = ScriptArgs::new()
            .text(kind)
            .text(name)
            .text(key)
            .text(first)
            .text(second)
            .text(r.holder)
            .text(r.request.as_str())
            .text(lease.micros());
        let mut reply = self.step(ScriptName::ReserveQuota, args).await?;
        let tag = reply.text()?;
        match tag.as_str() {
            "taken" => reply.finish().map(|()| Reserved::Taken),
            "refused" => {
                let retry_after = Duration::from_micros(reply.number::<u64>()?);
                let mut confirmed = reply.nested()?;
                let mut lapsed = reply.nested()?;
                reply.finish()?;
                let holders = |ids: &mut Fields| {
                    let mut holders: Vec<CallId> = Vec::new();
                    while !ids.is_empty() {
                        holders.push(ids.parse()?);
                    }
                    holders.sort();
                    Ok::<_, BackendError>(holders)
                };
                Ok(Reserved::Refused {
                    retry_after,
                    confirmed_holders: holders(&mut confirmed)?,
                    lapsed_holders: holders(&mut lapsed)?,
                })
            }
            "lease_unusable" => Err(unusable("lease of the reservation")),
            _ => Err(reply.unknown_tag(&tag)),
        }
    }

    async fn confirm_quota(&self, key_hash: [u8; 32], holder: &CallId) -> Result<Confirmation> {
        let args = ScriptArgs::new().text(hex(&key_hash)).text(holder);
        let mut reply = self.step(ScriptName::ConfirmQuota, args).await?;
        let tag = reply.text()?;
        reply.finish()?;
        match tag.as_str() {
            "confirmed" => Ok(Confirmation::Confirmed),
            "missing" => Ok(Confirmation::Missing),
            _ => Err(BackendError::Invalid {
                detail: format!("confirm_quota answered {tag:?}"),
            }),
        }
    }

    async fn release_quota(
        &self,
        key_hash: [u8; 32],
        holder: &CallId,
        request: &ReservationRequestId,
    ) -> Result<bool> {
        let args = ScriptArgs::new()
            .text(hex(&key_hash))
            .text(holder)
            .text(request.as_str());
        let mut reply = self.step(ScriptName::ReleaseQuota, args).await?;
        let gone = reply.int()? == 1;
        reply.finish().map(|()| gone)
    }

    async fn free_place(&self, key_hash: [u8; 32], holder: &CallId) -> Result<bool> {
        let args = ScriptArgs::new().text(hex(&key_hash)).text(holder);
        let mut reply = self.step(ScriptName::FreePlace, args).await?;
        let held = reply.int()? == 1;
        reply.finish().map(|()| held)
    }

    async fn slot_holds(&self, after: Option<SlotHoldCursor>, batch: u32) -> Result<Vec<SlotHold>> {
        let cursor = after.map_or_else(String::new, |cursor| hex(&cursor.key_hash));
        let args = ScriptArgs::new().text(cursor).text(batch);
        let reply = self.step(ScriptName::SlotHolds, args).await?;
        let mut holds = Vec::new();
        for mut row in reply.rows()? {
            let key_text = row.text()?;
            let key_hash = unhex(&key_text, &row)?;
            let holder: CallId = row.parse()?;
            let state = match row.text()?.as_str() {
                "confirmed" => HoldState::Confirmed,
                "lapsed" => HoldState::Reserved { lapsed: true },
                "reserved" => HoldState::Reserved { lapsed: false },
                other => return Err(row.unexpected_word("a hold state", other)),
            };
            row.finish()?;
            holds.push(SlotHold {
                key_hash,
                holder,
                state,
            });
        }
        holds.sort_by_key(|hold| (hold.key_hash, hold.holder));
        if let Some(cursor) = after {
            holds.retain(|hold| (hold.key_hash, hold.holder) > (cursor.key_hash, cursor.holder));
        }
        holds.truncate(usize::try_from(batch).unwrap_or(usize::MAX));
        Ok(holds)
    }

    async fn peek_admission(&self, c: &NewCall) -> Result<AdmissionPeek> {
        let (admitting, reply) = self.admitted_as(c, "peek").await?;
        let mut fields = Fields::new(ScriptName::Admit, reply.clone())?;
        match fields.text()?.as_str() {
            "open" => fields.finish().map(|()| AdmissionPeek::Open),
            "key_held" => {
                let holder = fields.parse()?;
                fields.finish().map(|()| AdmissionPeek::KeyHeld(holder))
            }
            _ => admitting.outcome(reply).map(AdmissionPeek::Answered),
        }
    }

    async fn admit_placed(&self, c: NewCall, placement: Placement) -> Result<PlacedAdmission> {
        let mode = match placement {
            Placement::Reserved => "placed",
            Placement::Attaching => "attaching",
        };
        let (admitting, reply) = self.admitted_as(&c, mode).await?;
        let mut fields = Fields::new(ScriptName::Admit, reply.clone())?;
        match fields.text()?.as_str() {
            "fenced" => Err(BackendError::Conflict {
                detail: format!(
                    "the admission of call {} was fenced: the place reserved for it was taken back",
                    c.call_id
                ),
            }),
            "key_free" => fields.finish().map(|()| PlacedAdmission::KeyFree),
            _ => admitting.outcome(reply).map(PlacedAdmission::Admitted),
        }
    }

    async fn close_ops(
        &self,
        owner: &ClosureOwner,
        ops: &BTreeSet<OpId>,
        lease: Duration,
    ) -> Result<OpsClosing> {
        let lease = ttl(lease)?;
        let args = ops.iter().fold(
            ScriptArgs::new().text(owner.as_str()).text(lease.micros()),
            ScriptArgs::text,
        );
        let mut reply = self.step(ScriptName::CloseOps, args).await?;
        let tag = reply.text()?;
        reply.finish()?;
        match tag.as_str() {
            "closed" => Ok(OpsClosing::Closed),
            "occupied" => Ok(OpsClosing::Occupied),
            "lease_unusable" => Err(unusable("lease of the closure")),
            _ => Err(BackendError::Invalid {
                detail: format!("close_ops answered {tag:?}"),
            }),
        }
    }

    async fn ops_closed_for(&self, owner: &ClosureOwner, ops: &BTreeSet<OpId>) -> Result<bool> {
        let args = ops
            .iter()
            .fold(ScriptArgs::new().text(owner.as_str()), |args, op| {
                args.text(op)
            });
        let mut reply = self.step(ScriptName::OpsClosedFor, args).await?;
        let tag = reply.text()?;
        reply.finish()?;
        match tag.as_str() {
            "closed" => Ok(true),
            "open" => Ok(false),
            _ => Err(BackendError::Invalid {
                detail: format!("ops_closed_for answered {tag:?}"),
            }),
        }
    }

    async fn reclaim_ops(&self, package: &ContractPackage, ops: &BTreeSet<OpId>) -> Result<bool> {
        let args = ops
            .iter()
            .fold(ScriptArgs::new().text(package), ScriptArgs::text);
        let mut reply = self.step(ScriptName::ReclaimOps, args).await?;
        let tag = reply.text()?;
        reply.finish()?;
        match tag.as_str() {
            "stands" => Ok(true),
            "gone" => Ok(false),
            _ => Err(BackendError::Invalid {
                detail: format!("reclaim_ops answered {tag:?}"),
            }),
        }
    }

    async fn look_for_live_call(
        &self,
        op: &OpId,
        after: Option<&CallId>,
        limit: NonZeroU32,
    ) -> Result<LiveCallLook> {
        let args = ScriptArgs::new()
            .text(op)
            .text(after.map_or_else(String::new, ToString::to_string))
            .text(limit);
        let mut reply = self.step(ScriptName::LookForLiveCall, args).await?;
        let tag = reply.text()?;
        let look = match tag.as_str() {
            "found" => LiveCallLook::Found,
            "clear" => LiveCallLook::Clear,
            "more" => {
                let last = reply.text()?;
                LiveCallLook::More {
                    after: last.parse().map_err(|_unparsed| BackendError::Invalid {
                        detail: format!("look_for_live_call named the call {last:?}"),
                    })?,
                }
            }
            _ => {
                return Err(BackendError::Invalid {
                    detail: format!("look_for_live_call answered {tag:?}"),
                });
            }
        };
        reply.finish()?;
        Ok(look)
    }

    async fn clear_lapsed_op_closures(&self, ops: &BTreeSet<OpId>) -> Result<()> {
        let args = ops.iter().fold(ScriptArgs::new(), ScriptArgs::text);
        self.acknowledged(ScriptName::ClearLapsedOpClosures, args)
            .await
    }

    async fn delete_contract_closed(
        &self,
        owner: &ClosureOwner,
        package: &ContractPackage,
        expect_seq: Seq,
        ops: &BTreeSet<OpId>,
    ) -> Result<ContractDeletion> {
        self.delete_contract_under(Some(owner), package, expect_seq, ops)
            .await
    }

    async fn reopen_ops(&self, owner: &ClosureOwner, ops: &BTreeSet<OpId>) -> Result<()> {
        let args = ops
            .iter()
            .fold(ScriptArgs::new().text(owner.as_str()), |args, op| {
                args.text(op)
            });
        self.acknowledged(ScriptName::ReopenOps, args).await
    }

    async fn fence_admission(&self, call_id: &CallId, retention: Duration) -> Result<Fence> {
        let retention = ttl(retention)?;
        let args = ScriptArgs::new().text(call_id).text(retention.micros());
        let mut reply = self.step(ScriptName::FenceAdmission, args).await?;
        let tag = reply.text()?;
        reply.finish()?;
        match tag.as_str() {
            "exists" => Ok(Fence::Exists),
            "fenced" => Ok(Fence::Fenced),
            "retention_unusable" => Err(unusable("retention of the fence")),
            _ => Err(BackendError::Invalid {
                detail: format!("fence_admission answered {tag:?}"),
            }),
        }
    }

    async fn take_credit(
        &self,
        reg_id: &RegId,
        session: &SessionId,
        claim_id: &ClaimId,
    ) -> Result<CreditTaken> {
        let args = ScriptArgs::new().text(reg_id).text(session).text(claim_id);
        let mut reply = self.step(ScriptName::TakeCredit, args).await?;
        let tag = reply.text()?;
        reply.finish()?;
        match tag.as_str() {
            "taken" => Ok(CreditTaken::Taken),
            "held" => Ok(CreditTaken::Held),
            "no_credits" => Ok(CreditTaken::NoCredits),
            "registration_not_live" => Ok(CreditTaken::RegistrationNotLive),
            _ => Err(BackendError::Invalid {
                detail: format!("take_credit answered {tag:?}"),
            }),
        }
    }

    async fn give_credit(&self, reg_id: &RegId, claim_id: &ClaimId) -> Result<()> {
        let args = ScriptArgs::new().text(reg_id).text(claim_id);
        self.acknowledged(ScriptName::GiveCredit, args).await
    }

    async fn spend_credits(
        &self,
        reg_id: &RegId,
        claim_id: &ClaimId,
        invocations: u32,
    ) -> Result<()> {
        let args = ScriptArgs::new()
            .text(reg_id)
            .text(claim_id)
            .text(invocations);
        self.acknowledged(ScriptName::SpendCredits, args).await
    }

    async fn settle_credits(
        &self,
        reg_id: &RegId,
        claim_id: &ClaimId,
        invocations: u32,
    ) -> Result<()> {
        let args = ScriptArgs::new()
            .text(reg_id)
            .text(claim_id)
            .text(invocations);
        self.acknowledged(ScriptName::SettleCredits, args).await
    }

    async fn free_credits(&self, reg_ids: &[RegId]) -> Result<Vec<u32>> {
        let args = ScriptArgs::new().list(reg_ids.iter());
        let mut reply = self.step(ScriptName::FreeCredits, args).await?;
        let mut free = Vec::with_capacity(reg_ids.len());
        while !reply.is_empty() {
            free.push(reply.number::<u32>()?);
        }
        Ok(free)
    }

    async fn dispatch_and_claim_gated(
        &self,
        call: &CallId,
        d: DispatchSpec,
        claim: LocalClaim,
        credit: Option<CreditDecision>,
        room: &GroupRoom,
    ) -> Result<GatedDispatch> {
        let step = DispatchClaiming::new(*call, &d, &claim)?;
        let reply = self
            .run(
                ScriptName::DispatchAndClaim,
                &step.args_gated(credit, Some(room)),
            )
            .await?;
        step.gated(reply)
    }

    async fn claim_invocations_gated(
        &self,
        c: ClaimRequest,
        room: &GroupRoom,
    ) -> Result<GatedClaim> {
        let claiming = Claiming::new(&c)?;
        let reply = self
            .run(ScriptName::Claim, &claiming.args_in("claim", Some(room)))
            .await?;
        claiming.gated(reply)
    }

    async fn group_running(&self, op: &OpId, group: &GroupName) -> Result<u32> {
        let args = ScriptArgs::new().text(op).text(group);
        let mut reply = self.step(ScriptName::GroupRunning, args).await?;
        reply.number::<u32>()
    }

    async fn lock_group(
        &self,
        op: &OpId,
        group: &GroupName,
        holder: &ClaimId,
        lease: Duration,
    ) -> Result<bool> {
        let lease = ttl(lease)?;
        let args = ScriptArgs::new()
            .text(op)
            .text(group)
            .text(holder)
            .text(lease.micros());
        let mut reply = self.step(ScriptName::LockGroup, args).await?;
        let tag = reply.text()?;
        reply.finish()?;
        match tag.as_str() {
            "locked" => Ok(true),
            "refused" => Ok(false),
            "lease_unusable" => Err(unusable("lease of the group lock")),
            _ => Err(BackendError::Invalid {
                detail: format!("lock_group answered {tag:?}"),
            }),
        }
    }

    async fn unlock_group(&self, op: &OpId, group: &GroupName, holder: &ClaimId) -> Result<()> {
        let args = ScriptArgs::new().text(op).text(group).text(holder);
        self.acknowledged(ScriptName::UnlockGroup, args).await
    }

    async fn open_claim_anchor(
        &self,
        claim: &AnchoredClaim,
        owner: &AnchorOwner,
        lease: Duration,
        retention: Duration,
    ) -> Result<AnchorOpening> {
        let lease = ttl(lease)?;
        let retention = ttl(retention)?;
        let args = ScriptArgs::new()
            .text(claim.key())
            .text(owner.as_str())
            .text(lease.micros())
            .text(retention.micros());
        let mut reply = self.step(ScriptName::OpenClaimAnchor, args).await?;
        let tag = reply.text()?;
        let anchor = match tag.as_str() {
            "absent" => ClaimAnchor::Absent,
            "open" => ClaimAnchor::Open,
            "held" => ClaimAnchor::Held(ShardIndex::new(reply.number::<u16>()?)),
            "occupied" => return reply.finish().map(|()| AnchorOpening::Occupied),
            "retention_unusable" => return Err(unusable("retention of the claim anchor")),
            _ => return Err(reply.unknown_tag(&tag)),
        };
        reply.finish().map(|()| AnchorOpening::Opened(anchor))
    }

    async fn settle_claim_anchor(
        &self,
        claim: &AnchoredClaim,
        owner: &AnchorOwner,
        to: ClaimAnchor,
        retention: Duration,
    ) -> Result<()> {
        let retention = ttl(retention)?;
        let (state, shard) = match to {
            ClaimAnchor::Absent => ("absent", 0),
            ClaimAnchor::Open => ("open", 0),
            ClaimAnchor::Held(shard) => ("held", shard.get()),
        };
        let args = ScriptArgs::new()
            .text(claim.key())
            .text(owner.as_str())
            .text(state)
            .text(shard)
            .text(retention.micros());
        let mut reply = self.step(ScriptName::SettleClaimAnchor, args).await?;
        let tag = reply.text()?;
        match tag.as_str() {
            "ok" => reply.finish(),
            "retention_unusable" => Err(unusable("retention of the claim anchor")),
            _ => Err(reply.unknown_tag(&tag)),
        }
    }

    async fn replay_claim(&self, c: &ClaimRequest) -> Result<Option<Claimed>> {
        let claiming = Claiming::new(c)?;
        let reply = self
            .run(ScriptName::Claim, &claiming.args_in("replay", None))
            .await?;
        claiming.replayed(reply)
    }

    async fn replay_expired(
        &self,
        claim_id: &ClaimId,
        kind: ExpiryKind,
        batch: u32,
        claim_ttl: Duration,
    ) -> Result<Option<Vec<Expired>>> {
        let claim = ExpiryClaim::new(kind, batch, claim_ttl, claim_id)?;
        let reply = self
            .run(ScriptName::ClaimExpired, &claim.args_replaying(true))
            .await?;
        claim.replayed(reply)
    }
}
