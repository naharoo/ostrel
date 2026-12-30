use ostrel_gateway_proto::identifiers::{CallId, ContractPackage, GroupName, OpId, RegId};

use std::num::NonZeroU32;
use std::time::Duration;

use std::collections::BTreeSet;

use crate::Result;
use crate::backend::Backend;
use crate::types::{
    AdmissionPeek, AnchorOpening, AnchorOwner, AnchoredClaim, ClaimAnchor, ClaimId, ClaimRequest,
    Claimed, ClosureOwner, Confirmation, ContractDeletion, CreditDecision, CreditTaken,
    DispatchSpec, Expired, ExpiryKind, Fence, GatedClaim, GatedDispatch, GroupRoom, LiveCallLook,
    LocalClaim, NewCall, OpsClosing, PlacedAdmission, Placement, QuotaReservation,
    ReservationRequestId, Reserved, Seq, SessionId, SlotHold, SlotHoldCursor,
};

/// A Backend that can be one shard of a sharded Backend: besides the port, it takes part in the steps that span
/// shards. A Backend that does not implement this trait cannot be given to the router of shards, so a deployment
/// of an adapter that cannot shard fails to build instead of failing a call at run time.
///
/// Every step is one atomic transition of the shard and idempotent where a caller may repeat it, and every time it
/// compares is the clock of the shard that runs it.
#[async_trait::async_trait]
pub trait ShardableBackend: Backend {
    /// On the shard that enforces a quota of a call that another shard holds: takes the holder a place under the
    /// quota. A concurrency quota is full when the places held, those confirmed and those whose lease has not
    /// lapsed, are its `max_in_flight`; a rate quota decides and consumes as `admit` does. Asking again for the
    /// place of a holder that holds one attaches to it and consumes nothing more: each asking is a claim on the
    /// place, which [`Self::release_quota`] gives up one at a time. A place nobody confirms lapses with its lease and
    /// is then freed only by [`Self::free_place`], after the caller fenced the admission of the holder.
    async fn reserve_quota(&self, r: QuotaReservation) -> Result<Reserved>;

    /// Makes the place of `holder` under the quota of `key_hash` last until the call ends; a confirmed rate place
    /// stays until its lease ends, so that a resent reservation attaches to it. Idempotent; a holder with no place
    /// is answered [`Confirmation::Missing`] and nothing changes.
    async fn confirm_quota(&self, key_hash: [u8; 32], holder: &CallId) -> Result<Confirmation>;

    /// Gives up the claim `request` had on the place of `holder`, which is nothing to give up the second time: the place is freed when no claim remains and it
    /// was never confirmed, and a rate place returns to what it was if nobody has consumed it since. A confirmed
    /// place is the call's and is not touched. Answers whether the place is gone.
    async fn release_quota(
        &self,
        key_hash: [u8; 32],
        holder: &CallId,
        request: &ReservationRequestId,
    ) -> Result<bool>;

    /// Frees the place of `holder` whatever claims and confirmation it has: the call it was taken for has ended or
    /// was never admitted. Answers whether a place was held.
    async fn free_place(&self, key_hash: [u8; 32], holder: &CallId) -> Result<bool>;

    /// Up to `batch` of the places calls of other shards hold under the concurrency quotas this shard enforces,
    /// after `after`, in the order of quota key and holder.
    async fn slot_holds(&self, after: Option<SlotHoldCursor>, batch: u32) -> Result<Vec<SlotHold>>;

    /// What admitting `c` would come to as far as a quota decides it, without admitting it.
    async fn peek_admission(&self, c: &NewCall) -> Result<AdmissionPeek>;

    /// Admits a call whose quotas were taken by reservations: `c` carries none. A call that was to attach to the
    /// holder of its key and finds the key free is not admitted ([`PlacedAdmission::KeyFree`]). A call whose
    /// admission was fenced is refused as [`crate::BackendError::Conflict`].
    async fn admit_placed(&self, c: NewCall, placement: Placement) -> Result<PlacedAdmission>;

    /// In one step: whether the shard holds a record of the call, and if it does not, a mark that refuses its
    /// admission from now on until `retention` has passed on the clock of this shard.
    async fn fence_admission(&self, call_id: &CallId, retention: Duration) -> Result<Fence>;

    /// On the shard that keeps the credits of a registration: takes one for the claim `claim_id` if the
    /// registration is live, held by `session` and has one left. Asking again with the same claim id attaches to
    /// the credit it holds and takes no second one.
    async fn take_credit(
        &self,
        reg_id: &RegId,
        session: &SessionId,
        claim_id: &ClaimId,
    ) -> Result<CreditTaken>;

    /// Gives back the credit taken for `claim_id` when the step it was taken for claimed nothing. Idempotent; a
    /// claim that holds no credit changes nothing.
    async fn give_credit(&self, reg_id: &RegId, claim_id: &ClaimId) -> Result<()>;

    /// Counts the `invocations` the claim `claim_id` took on another shard against the credits of the
    /// registration, as a claim does. Idempotent by claim id.
    async fn spend_credits(
        &self,
        reg_id: &RegId,
        claim_id: &ClaimId,
        invocations: u32,
    ) -> Result<()>;

    /// Lowers what the claim `claim_id` counted against the credits of the registration to `invocations`, when it
    /// counted more: a claim counts what it may take before it starts, and keeps what it took. Idempotent.
    async fn settle_credits(
        &self,
        reg_id: &RegId,
        claim_id: &ClaimId,
        invocations: u32,
    ) -> Result<()>;

    /// The credits each registration has left on this shard, in the order asked; zero for one it does not hold.
    async fn free_credits(&self, reg_ids: &[RegId]) -> Result<Vec<u32>>;

    /// `dispatch_and_claim` for a call of a group that may be limited, and for a registration whose credits may be
    /// kept on another shard: with `credit`, the step does not ask its own copy of the registration for credits and
    /// takes `credit` as the answer. A call with a group limit is passed over for want of `room` naming its op: the
    /// step then writes nothing and answers [`GatedDispatch::Wanting`].
    async fn dispatch_and_claim_gated(
        &self,
        call: &CallId,
        d: DispatchSpec,
        claim: LocalClaim,
        credit: Option<CreditDecision>,
        room: &GroupRoom,
    ) -> Result<GatedDispatch>;

    /// `claim_invocations` that starts the attempt of a candidate with a group limit only when `room` names its op,
    /// counting the attempts the room says run elsewhere with those of this shard; the ops whose candidates it
    /// passed over for want of room are answered.
    async fn claim_invocations_gated(
        &self,
        c: ClaimRequest,
        room: &GroupRoom,
    ) -> Result<GatedClaim>;

    /// How many attempts of `op` run in `group` on this shard, as a group limit counts them.
    async fn group_running(&self, op: &OpId, group: &GroupName) -> Result<u32>;

    /// On the shard that enforces the group limit of `op` in `group`: takes the lock that lets one claim at a time
    /// start limited attempts of it, for `lease` on the clock of this shard. `holder` is the token of one send of a
    /// claim, never the claim id, so that a resend neither takes nor frees the lock of a send whose step is still
    /// on its way. Taking it again as the holder attaches; a lock another holder has, whose lease has not lapsed, is
    /// refused (`false`).
    async fn lock_group(
        &self,
        op: &OpId,
        group: &GroupName,
        holder: &ClaimId,
        lease: Duration,
    ) -> Result<bool>;

    /// Gives up the lock of `holder`; a lock another holder has, or nobody, is left as it is. Idempotent.
    async fn unlock_group(&self, op: &OpId, group: &GroupName, holder: &ClaimId) -> Result<()>;

    /// What the shard answered the claim `c` when it was made, if the shard remembers it, and nothing written: a
    /// claim that has none here, or whose window has passed, is answered `None`. A claim id used for another claim
    /// is a [`crate::BackendError::Conflict`], as it is for `claim_invocations`. The router asks every shard before it
    /// lets any claim afresh, so that a claim id is never given entries on two shards.
    async fn replay_claim(&self, c: &ClaimRequest) -> Result<Option<Claimed>>;

    /// The entries the live claim `claim_id` of `kind` still holds on this shard, earliest due first, and nothing
    /// written; `None` when the shard has no live claim of that id. A `batch` or `claim_ttl` other than the claim's is
    /// [`crate::BackendError::Invalid`], as it is for `claim_expired`.
    async fn replay_expired(
        &self,
        claim_id: &ClaimId,
        kind: ExpiryKind,
        batch: u32,
        claim_ttl: Duration,
    ) -> Result<Option<Vec<Expired>>>;

    /// On the shard that anchors `claim`, in one step: where no live mark of the claim is held by another owner's
    /// send, the mark becomes `owner`'s, [`ClaimAnchor::Open`] until `lease` has passed on the clock of this shard
    /// and kept for `retention`, and what the shard said of the claim before is answered
    /// ([`AnchorOpening::Opened`]); where another owner's mark is still within its lease, nothing is changed and
    /// the answer is [`AnchorOpening::Occupied`]. The router calls it before any shard is asked to claim, so that
    /// one claim id is sent through one router at a time, and a claim sent again through another router, or after
    /// a restart, finds where its entries may be.
    async fn open_claim_anchor(
        &self,
        claim: &AnchoredClaim,
        owner: &AnchorOwner,
        lease: Duration,
        retention: Duration,
    ) -> Result<AnchorOpening>;

    /// In one step, closes `ops` to admission for `owner` until `lease` has passed on the clock of this shard: the
    /// shard refuses `admit` and `admit_placed` of a call of any of them, as not executed with an
    /// [`crate::types::OpClosureRefusal`], unless it is a send of a call the shard holds already or an answer it
    /// holds for one. Closing again as the owner renews the closure; where another owner's closure of any of the ops
    /// is within its lease nothing is changed and the answer is [`OpsClosing::Occupied`]. A closure whose lease has
    /// passed is taken over. A `lease` the shard cannot represent is [`crate::BackendError::Invalid`].
    async fn close_ops(
        &self,
        owner: &ClosureOwner,
        ops: &BTreeSet<OpId>,
        lease: Duration,
    ) -> Result<OpsClosing>;

    /// Whether every op of `ops` is closed to admission for `owner` now, which is so only if it has been since the
    /// closure was made: a closure whose lease has passed, or that another owner took over, is not.
    async fn ops_closed_for(&self, owner: &ClosureOwner, ops: &BTreeSet<OpId>) -> Result<bool>;

    /// Whether the contract `package` stands on this shard, which is the home shard, and in that one step ends the
    /// closures of `ops` here, whoever made them: a deletion that closed them has no closure to write under, and is
    /// refused as not executed. `false`, and nothing ended, where the contract was deleted or never pushed. A router
    /// asks it of an admission that found a closure whose lease passed and was not reopened, so that the admission
    /// and the deletion of the contract are ordered by this step alone and never by the clocks of two shards.
    async fn reclaim_ops(&self, package: &ContractPackage, ops: &BTreeSet<OpId>) -> Result<bool>;

    /// One page of the look for a call of `op` that is not terminal and has not expired: it reads at most `limit`
    /// members of the index of the calls of the op in flight, in the order of their call ids and after `after`, and
    /// so costs what the page costs and not what the shard retains. [`LiveCallLook::More`] names where the next page
    /// begins, as the page was full and members follow.
    async fn look_for_live_call(
        &self,
        op: &OpId,
        after: Option<&CallId>,
        limit: NonZeroU32,
    ) -> Result<LiveCallLook>;

    /// Opens the ops of `ops` whose closure's lease has passed, whoever made them; a closure within its lease is left
    /// as it is. Idempotent.
    async fn clear_lapsed_op_closures(&self, ops: &BTreeSet<OpId>) -> Result<()>;

    /// Deletes the contract as [`crate::Backend::delete_contract`] does, and in the same step asks that every op of
    /// `ops` is closed for `owner` on this shard within its lease: a deletion that would be written under a closure
    /// that lapsed, was ended by [`ShardableBackend::reclaim_ops`], or never was, is refused as not executed.
    async fn delete_contract_closed(
        &self,
        owner: &ClosureOwner,
        package: &ContractPackage,
        expect_seq: Seq,
        ops: &BTreeSet<OpId>,
    ) -> Result<ContractDeletion>;

    /// Opens the ops of `ops` that `owner` closed; one that is closed by another owner, or is not closed, is left as
    /// it is. Idempotent.
    async fn reopen_ops(&self, owner: &ClosureOwner, ops: &BTreeSet<OpId>) -> Result<()>;

    /// Ends the send of `owner` on the shard that anchors `claim`: the mark says where the entries are on, or that
    /// it has none ([`ClaimAnchor::Absent`], which removes it), or that any shard may hold them
    /// ([`ClaimAnchor::Open`]), kept for `retention` on the clock of this shard. A mark that is not `owner`'s, or
    /// is not there, is left as it is. Idempotent.
    async fn settle_claim_anchor(
        &self,
        claim: &AnchoredClaim,
        owner: &AnchorOwner,
        to: ClaimAnchor,
        retention: Duration,
    ) -> Result<()>;
}
