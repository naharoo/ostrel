use std::collections::BTreeSet;
use std::num::NonZeroU32;
use std::sync::atomic::Ordering;
use std::time::Duration;

use ostrel_gateway_proto::identifiers::{AttemptRef, CallId, ContractPackage, OpId, RegId};
use ostrel_gateway_proto::ostrel::gateway::v1::BranchResult;
use ostrel_values::{DekId, NodeId, Ts};

use super::ShardedBackend;
use super::anchor::Suspects;
use super::claim_start::start_shard;
use super::counts::merge_counts;
use super::events::MergedEvents;
use super::layout_agreement::agreed_layout;
use super::listing::{Answered, Fetched, answered, cursor_of, merge, resumed};
use super::routes::{
    all_placed, notify_shard, place, positions_by_shard, slot_of_key, slot_of_selector,
    subscribe_shards,
};
use super::tagged::{tag, untag};
use super::unanswered::traced_to;
use crate::types::quota_terms;
use crate::types::{
    Admission, AnchoredClaim, AppendResult, AttemptProgress, AttemptResult, AttemptState,
    AuditEvent, AuditFilter, CallFilter, CallRecord, CallSelector, CallStatus, CallSummary,
    CallsShown, CancelRequest, CancelResult, Capabilities, Channel, ClaimAnchor, ClaimId,
    ClaimRequest, Claimed, ClusterCounts, Completion, ContractChanges, ContractDeletion,
    DedupRecord, Deregistration, DispatchSpec, DispatchedClaim, Event, EventStream, Expired,
    ExpiryId, ExpiryKind, GroupInfo, LeaseState, LocalClaim, NewCall, Next, NodeInfo, Page, Paged,
    PutRevision, RegFilter, RegRenewal, Registration, RegistrationInfo, Resolve, ResolveTarget,
    Revision, RevisionMeta, RevisionNumber, RevisionWrite, SamplerLease, Seq, SessionId,
    StoredResult, StreamItem, StreamRef, StreamState, SweepKind, Transition, WaitAnswer, WaitEntry,
    WrappedDek, check_wait_batch,
};
use crate::{Backend, BackendError, Result, ShardIndex, ShardableBackend};

const CALLS_SCANNED_PER_PAGE: u32 = 256;

fn refused(detail: impl Into<String>) -> BackendError {
    BackendError::Invalid {
        detail: detail.into(),
    }
}

/// A shard that cannot be reached holds no copy of a registration, which can only make its claims find fewer
/// Responders; any other failure is a defect and propagates.
fn skipping_unreachable<T>(answer: Result<T>) -> Result<Option<T>> {
    match answer {
        Ok(answered) => Ok(Some(answered)),
        Err(error) if error.is_retryable() => Ok(None),
        Err(error) => Err(error),
    }
}

fn resolve_call(target: &ResolveTarget) -> CallId {
    match target {
        ResolveTarget::Attempt(attempt) => attempt.call_id,
        ResolveTarget::Branch { call_id, .. }
        | ResolveTarget::Unclaimed { call_id, .. }
        | ResolveTarget::Call(call_id) => *call_id,
    }
}

impl<B: ShardableBackend> ShardedBackend<B> {
    /// The calls of every shard merged by call id. With `skip_unreachable` a shard out of reach is named in the
    /// answer; without it any shard that fails fails the listing.
    async fn calls_shown_of(
        &self,
        f: CallFilter,
        page: Page,
        skip_unreachable: bool,
    ) -> Result<CallsShown> {
        if self.only_shard() {
            return self.home()?.calls(f, page).await.map(CallsShown::Complete);
        }
        let resumed = resumed(page.after, self.shards.len())?;
        let page = Page {
            after: resumed.after,
            limit: page.limit,
        };
        let mut answers = Vec::with_capacity(self.shards.len());
        for (index, shard) in self.map.shards().zip(self.shards.iter()) {
            answers.push(
                shard
                    .calls(f.clone(), page.clone())
                    .await
                    .map_err(|error| traced_to(index, error))
                    .map(|paged| Fetched {
                        items: paged.items,
                        more: paged.next.is_some(),
                    }),
            );
        }
        let answered = if skip_unreachable {
            answered(answers, self.map.home_shard())?
        } else {
            Answered {
                fetched: answers.into_iter().collect::<Result<Vec<_>>>()?,
                unanswered: Vec::new(),
            }
        };
        let limit = usize::try_from(page.limit.get()).unwrap_or(usize::MAX);
        let merged = merge(answered.fetched, limit, |call: &CallSummary| call.call_id);
        let mut missed = if skip_unreachable {
            resumed.skipped
        } else {
            Vec::new()
        };
        missed.extend(answered.unanswered);
        missed.sort();
        missed.dedup();
        let next = match merged.items.last() {
            Some(last) if merged.more => Some(cursor_of(&last.call_id.to_string(), &missed)?),
            _ => None,
        };
        let shown = Paged {
            items: merged.items,
            next,
        };
        Ok(if missed.is_empty() {
            CallsShown::Complete(shown)
        } else {
            CallsShown::Partial {
                shown,
                unanswered: missed,
            }
        })
    }

    /// The shards in the order a call of `claim_id` visits them.
    fn visit_order(&self, claim_id: &ClaimId) -> Vec<ShardIndex> {
        let first = usize::from(start_shard(claim_id, self.map.shard_count()).get());
        let all: Vec<ShardIndex> = self.map.shards().collect();
        all.iter()
            .cycle()
            .skip(first)
            .take(all.len())
            .copied()
            .collect()
    }

    /// The ops of `ops` that have a call, on any shard, that is not terminal.
    /// Whether `package` has revisions at `expect_seq`: only then is the use of its ops what decides a deletion,
    /// as a moved sequence, a contract deleted already and an unknown one are answered by the home shard first.
    async fn contract_stands_at(&self, package: &ContractPackage, expect_seq: Seq) -> Result<bool> {
        let home = self.home()?;
        Ok(home.contracts(expect_seq).await?.seq == expect_seq
            && !home.revisions(package).await?.is_empty())
    }

    async fn ops_with_live_calls(&self, ops: &BTreeSet<OpId>) -> Result<BTreeSet<OpId>> {
        let mut busy = BTreeSet::new();
        for op in ops {
            let filter = CallFilter {
                op: Some(op.clone()),
                ..CallFilter::default()
            };
            let mut after = None;
            loop {
                let page = Page {
                    after: after.take(),
                    limit: NonZeroU32::MIN.saturating_add(CALLS_SCANNED_PER_PAGE - 1),
                };
                let listed = self.calls(filter.clone(), page).await?;
                if listed.items.iter().any(|call| !call.state.is_terminal()) {
                    busy.insert(op.clone());
                    break;
                }
                match listed.next {
                    Some(next) => after = Some(next),
                    None => break,
                }
            }
        }
        Ok(busy)
    }

    /// The answer a shard of `order` already holds for the claim, if any does, whatever the shards before it hold
    /// now: the first holder in the order answers. Only the shards up to the last that `suspects` names are asked:
    /// the others cannot hold entries under the id. A suspect that cannot be asked refuses the claim, as starting
    /// it on another shard could give the id entries on two; a shard that is not a suspect and cannot be asked is
    /// passed, as a claim passes a shard that is down.
    async fn held_claim(
        &self,
        order: &[ShardIndex],
        request: &ClaimRequest,
        suspects: &Suspects,
    ) -> Result<Option<(ShardIndex, Claimed)>> {
        let mut passed_over = false;
        for (position, shard) in order.iter().take(suspects.asked_of(order)).enumerate() {
            let asked = ClaimRequest {
                continuation: if position == 0 {
                    request.continuation.clone()
                } else {
                    None
                },
                ..request.clone()
            };
            let held = match self.at(*shard)?.replay_claim(&asked).await {
                Ok(held) => held,
                Err(error) if error.proves_not_executed() && !suspects.include(*shard) => continue,
                Err(error) => return Err(error),
            };
            let Some(mut claimed) = held else { continue };
            passed_over |= claimed.passed_over;
            if !claimed.invocations.is_empty() || claimed.continuation.is_some() {
                claimed.passed_over = passed_over;
                return Ok(Some((*shard, claimed)));
            }
        }
        Ok(None)
    }

    /// The expired entries a live claim of the id still holds on a shard, if one does, asked as `held_claim` asks.
    async fn held_expired(
        &self,
        order: &[ShardIndex],
        claim_id: &ClaimId,
        kind: ExpiryKind,
        (batch, claim_ttl): (u32, Duration),
        suspects: &Suspects,
    ) -> Result<Option<(ShardIndex, Vec<Expired>)>> {
        for shard in order.iter().take(suspects.asked_of(order)) {
            let held = match self
                .at(*shard)?
                .replay_expired(claim_id, kind, batch, claim_ttl)
                .await
            {
                Ok(held) => held,
                Err(error) if error.proves_not_executed() && !suspects.include(*shard) => continue,
                Err(error) => return Err(error),
            };
            if let Some(held) = held.filter(|entries| !entries.is_empty()) {
                return Ok(Some((*shard, held)));
            }
        }
        Ok(None)
    }

    async fn claim_from(&self, first: ShardIndex, request: ClaimRequest) -> Result<Claimed> {
        let _making = self.making_claim(&request.claim_id).await;
        self.claim_from_visited(first, request).await
    }

    async fn claim_from_visited(
        &self,
        first: ShardIndex,
        request: ClaimRequest,
    ) -> Result<Claimed> {
        let mut order: Vec<ShardIndex> = self.map.shards().collect();
        let at = order.iter().position(|shard| *shard == first).unwrap_or(0);
        order.rotate_left(at);
        let claim = AnchoredClaim::Invocations(request.claim_id.clone());
        let anchor = self.open_anchor(&claim).await?;
        let suspects =
            Suspects::of(anchor, self.map.shards()).with(self.holder_of(&request.claim_id));
        match self.held_claim(&order, &request, &suspects).await {
            Ok(Some((shard, held))) => {
                self.settle_anchor(&claim, ClaimAnchor::Held(shard)).await;
                return self.answer_replayed_claim(&request, shard, held).await;
            }
            Ok(None) => {}
            Err(error) => {
                self.settle_anchor(&claim, anchor).await;
                return Err(error);
            }
        }
        match self.claim_in_order(order, request).await {
            Ok((claimed, held_on)) => {
                self.settle_anchor(
                    &claim,
                    held_on.map_or(ClaimAnchor::Absent, ClaimAnchor::Held),
                )
                .await;
                Ok(claimed)
            }
            Err(error) => {
                self.settle_anchor_after(&claim, &error).await;
                Err(error)
            }
        }
    }

    async fn answer_replayed_claim(
        &self,
        request: &ClaimRequest,
        shard: ShardIndex,
        mut held: Claimed,
    ) -> Result<Claimed> {
        self.reserve_credits_of(&request.reg_id, &request.claim_id, shard, request.max)
            .await?;
        self.settle_credits_of(
            &request.reg_id,
            &request.claim_id,
            shard,
            held.invocations.len(),
        )
        .await;
        held.continuation = held
            .continuation
            .map(|inner| tagged_continuation(shard, inner.as_str()))
            .transpose()?;
        self.remember_holder(&request.claim_id, shard);
        Ok(held)
    }

    /// Claims on the shards in turn until one answers entries: those, and the shard that holds them, or nothing.
    async fn claim_in_order(
        &self,
        order: Vec<ShardIndex>,
        mut request: ClaimRequest,
    ) -> Result<(Claimed, Option<ShardIndex>)> {
        let mut passed_over = false;
        for shard in order {
            self.reserve_credits_of(&request.reg_id, &request.claim_id, shard, request.max)
                .await?;
            let mut claimed = match self.claim_on(shard, request.clone()).await {
                Ok(claimed) => claimed,
                Err(error) if error.proves_not_executed() => {
                    self.settle_credits_of(&request.reg_id, &request.claim_id, shard, 0)
                        .await;
                    request.continuation = None;
                    continue;
                }
                Err(error) => return Err(error),
            };
            self.settle_credits_of(
                &request.reg_id,
                &request.claim_id,
                shard,
                claimed.invocations.len(),
            )
            .await;
            passed_over |= claimed.passed_over;
            if !claimed.invocations.is_empty() || claimed.continuation.is_some() {
                claimed.passed_over = passed_over;
                self.remember_holder(&request.claim_id, shard);
                claimed.continuation = claimed
                    .continuation
                    .map(|inner| tagged_continuation(shard, inner.as_str()))
                    .transpose()?;
                return Ok((claimed, Some(shard)));
            }
            request.continuation = None;
        }
        Ok((
            Claimed {
                invocations: Vec::new(),
                continuation: None,
                passed_over,
            },
            None,
        ))
    }

    async fn claim_expired_in_order(
        &self,
        order: Vec<ShardIndex>,
        claim_id: &ClaimId,
        kind: ExpiryKind,
        batch: u32,
        claim_ttl: Duration,
    ) -> Result<(Vec<Expired>, Option<ShardIndex>)> {
        for shard in order {
            let due = match self
                .at(shard)?
                .claim_expired(claim_id.clone(), kind, batch, claim_ttl)
                .await
            {
                Ok(due) => due,
                Err(error) if error.proves_not_executed() => continue,
                Err(error) => return Err(error),
            };
            if !due.is_empty() {
                self.remember_holder(claim_id, shard);
                return Ok((tagged_entries(shard, due)?, Some(shard)));
            }
        }
        Ok((Vec::new(), None))
    }

    fn subscribe_by_shard(&self, channels: &[Channel]) -> Vec<(ShardIndex, Vec<Channel>)> {
        let mut per_shard: std::collections::BTreeMap<ShardIndex, Vec<Channel>> =
            std::collections::BTreeMap::new();
        for channel in channels {
            for shard in subscribe_shards(self.map, channel) {
                per_shard.entry(shard).or_default().push(channel.clone());
            }
        }
        per_shard.into_iter().collect()
    }
}

/// Awaits the call to every shard, in order, and answers what each answered, or the first error once every shard
/// was asked: a write that one shard refuses is still made on the others, and made whole when sent again.
async fn collect_from_every<T>(
    calls: impl Iterator<Item = impl Future<Output = Result<T>>>,
) -> Result<Vec<T>> {
    let mut answers = Vec::new();
    let mut refused = None;
    for call in calls {
        match call.await {
            Ok(answer) => answers.push(answer),
            Err(error) => {
                refused.get_or_insert(error);
            }
        }
    }
    refused.map_or(Ok(answers), Err)
}

fn tagged_entries(shard: ShardIndex, entries: Vec<Expired>) -> Result<Vec<Expired>> {
    entries
        .into_iter()
        .map(|expired| {
            let id = ExpiryId::try_from(tag(shard, expired.id().as_str())).map_err(|error| {
                BackendError::Internal {
                    source: error.into(),
                }
            })?;
            Expired::new(id, expired.kind(), expired.subject().clone()).map_err(|error| {
                BackendError::Internal {
                    source: error.into(),
                }
            })
        })
        .collect()
}

fn tagged_continuation(shard: ShardIndex, inner: &str) -> Result<crate::types::ClaimContinuation> {
    crate::types::ClaimContinuation::try_from(tag(shard, inner)).map_err(|error| {
        BackendError::Internal {
            source: error.into(),
        }
    })
}

#[async_trait::async_trait]
impl<B: ShardableBackend> Backend for ShardedBackend<B> {
    fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }

    async fn now(&self) -> Result<Ts> {
        self.home()?.now().await
    }

    async fn layout_version(&self) -> Result<Option<u32>> {
        let mut found = Vec::with_capacity(self.shards.len());
        for shard in self.shards.iter() {
            found.push(shard.layout_version().await?);
        }
        agreed_layout(&found)
    }

    async fn migrate(&self, to: u32) -> Result<()> {
        collect_from_every(self.shards.iter().map(|shard| shard.migrate(to)))
            .await
            .map(|_every| ())
    }

    async fn put_revision(&self, w: RevisionWrite, expect_seq: Seq) -> Result<PutRevision> {
        self.home()?.put_revision(w, expect_seq).await
    }

    async fn delete_contract(
        &self,
        package: &ContractPackage,
        expect_seq: Seq,
        ops: &BTreeSet<OpId>,
    ) -> Result<ContractDeletion> {
        if !self.only_shard() {
            let busy = self.ops_with_live_calls(ops).await?;
            if !busy.is_empty() && self.contract_stands_at(package, expect_seq).await? {
                return Ok(ContractDeletion::InUse { ops: busy });
            }
        }
        self.home()?.delete_contract(package, expect_seq, ops).await
    }

    async fn contracts(&self, since: Seq) -> Result<ContractChanges> {
        self.home()?.contracts(since).await
    }

    async fn revision(
        &self,
        package: &ContractPackage,
        rev: RevisionNumber,
    ) -> Result<Option<Revision>> {
        self.home()?.revision(package, rev).await
    }

    async fn revisions(&self, package: &ContractPackage) -> Result<Vec<RevisionMeta>> {
        self.home()?.revisions(package).await
    }

    async fn node_heartbeat(&self, node: &NodeInfo, ttl: Duration) -> Result<()> {
        self.home()?.node_heartbeat(node, ttl).await
    }

    async fn node_leave(&self, node_id: &NodeId) -> Result<()> {
        self.home()?.node_leave(node_id).await
    }

    async fn nodes(&self) -> Result<Vec<NodeInfo>> {
        self.home()?.nodes().await
    }

    async fn acquire_sampler(&self, node: &NodeId, ttl: Duration) -> Result<SamplerLease> {
        self.home()?.acquire_sampler(node, ttl).await
    }

    async fn release_sampler(&self, node: &NodeId) -> Result<()> {
        self.home()?.release_sampler(node).await
    }

    async fn cluster_counts(&self) -> Result<ClusterCounts> {
        let mut per_shard = Vec::with_capacity(self.shards.len());
        for (index, shard) in self.map.shards().zip(self.shards.iter()) {
            per_shard.push(
                shard
                    .cluster_counts()
                    .await
                    .map_err(|error| traced_to(index, error))?,
            );
        }
        let merged = merge_counts(per_shard);
        if self.only_shard() {
            return Ok(merged);
        }
        self.counts_with_credits(merged).await
    }

    async fn register(&self, r: Registration) -> Result<RegId> {
        let home = self.map.home_shard();
        let reg_id = self.home()?.register(r.clone()).await?;
        for shard in self.map.shards().filter(|shard| *shard != home) {
            skipping_unreachable(self.at(shard)?.register(r.clone()).await)?;
        }
        Ok(reg_id)
    }

    async fn renew(&self, session: &SessionId, regs: &[RegRenewal]) -> Result<Vec<LeaseState>> {
        let home = self.map.home_shard();
        let mut renewed = self.home()?.renew(session, regs).await?;
        for shard in self.map.shards().filter(|shard| *shard != home) {
            let Some(states) = skipping_unreachable(self.at(shard)?.renew(session, regs).await)?
            else {
                continue;
            };
            if states.len() != renewed.len() {
                return Err(BackendError::Internal {
                    source: "shards renewed different numbers of registrations".into(),
                });
            }
            for (held, state) in renewed.iter_mut().zip(states) {
                *held = match (*held, state) {
                    (LeaseState::Ok { expires_at: a }, LeaseState::Ok { expires_at: b }) => {
                        LeaseState::Ok {
                            expires_at: a.min(b),
                        }
                    }
                    _ => LeaseState::Gone,
                };
            }
        }
        Ok(renewed)
    }

    async fn deregister(&self, reg_id: &RegId) -> Result<Deregistration> {
        let answers =
            collect_from_every(self.shards.iter().map(|shard| shard.deregister(reg_id))).await?;
        Ok(if answers.contains(&Deregistration::Removed) {
            Deregistration::Removed
        } else {
            Deregistration::Absent
        })
    }

    async fn members(&self, op: &OpId, asker: &NodeId) -> Result<Vec<GroupInfo>> {
        let home = self.map.home_shard();
        let mut groups = self.home()?.members(op, asker).await?;
        for shard in self.map.shards().filter(|shard| *shard != home) {
            let Some(infos) = skipping_unreachable(self.at(shard)?.members(op, asker).await)?
            else {
                continue;
            };
            for info in infos {
                if let Some(group) = groups.iter_mut().find(|held| held.group == info.group) {
                    group.running_attempts += info.running_attempts;
                }
            }
        }
        Ok(groups)
    }

    async fn registrations(&self, f: RegFilter, page: Page) -> Result<Paged<RegistrationInfo>> {
        self.home()?.registrations(f, page).await
    }

    async fn admit(&self, c: NewCall) -> Result<Admission> {
        if let Some(dedup) = &c.dedup
            && !self.only_shard()
            && dedup.slot() != c.call_id.slot()
        {
            return Err(refused(format!(
                "call {} is not made in the slot of its idempotency key",
                c.call_id
            )));
        }
        if !self.only_shard()
            && !c.quotas.is_empty()
            && let Ok(quotas) = quota_terms(&c)
        {
            return self.admit_under_quotas(c, quotas).await;
        }
        self.of_call(&c.call_id)?.admit(c).await
    }

    async fn wait(&self, entries: &[WaitEntry]) -> Result<Vec<WaitAnswer>> {
        check_wait_batch(entries)?;
        let mut answers: Vec<Option<WaitAnswer>> = entries.iter().map(|_| None).collect();
        for (shard, positions) in positions_by_shard(self.map, entries, |entry| entry.call) {
            let asked: Vec<WaitEntry> = positions
                .iter()
                .filter_map(|position| entries.get(*position).cloned())
                .collect();
            let given = self.at(shard)?.wait(&asked).await?;
            place(&mut answers, &positions, given)?;
        }
        all_placed(answers)
    }

    async fn dispatch(&self, call: &CallId, d: DispatchSpec) -> Result<Transition> {
        self.of_call(call)?.dispatch(call, d).await
    }

    async fn claim_invocations(&self, c: ClaimRequest) -> Result<Claimed> {
        if self.only_shard() {
            return self.home()?.claim_invocations(c).await;
        }
        let mut request = c;
        let first = match request.continuation.take() {
            None => start_shard(&request.claim_id, self.map.shard_count()),
            Some(continuation) => {
                let (shard, inner) = untag(continuation.as_str())
                    .ok_or_else(|| refused("the claim continuation is not one a claim gave"))?;
                request.continuation = Some(
                    crate::types::ClaimContinuation::try_from(inner).map_err(|error| {
                        refused(format!(
                            "the claim continuation is not one a claim gave: {error}"
                        ))
                    })?,
                );
                self.at(shard).map_err(|error| {
                    refused(format!(
                        "the claim continuation names a shard there is not: {error}"
                    ))
                })?;
                shard
            }
        };
        self.claim_from(first, request).await
    }

    async fn dispatch_and_claim(
        &self,
        call: &CallId,
        d: DispatchSpec,
        claim: LocalClaim,
    ) -> Result<DispatchedClaim> {
        self.dispatch_and_claim_with_credit(call, d, claim).await
    }

    async fn complete(&self, a: &AttemptRef, r: AttemptResult, next: Next) -> Result<Completion> {
        self.of_call(&a.call_id)?.complete(a, r, next).await
    }

    async fn resolve(&self, r: Resolve) -> Result<Transition> {
        self.of_call(&resolve_call(&r.target))?.resolve(r).await
    }

    async fn progress(&self, p: &[AttemptProgress]) -> Result<Vec<AttemptState>> {
        if p.is_empty() {
            return self.home()?.progress(p).await;
        }
        let mut answers: Vec<Option<AttemptState>> = p.iter().map(|_| None).collect();
        for (shard, positions) in positions_by_shard(self.map, p, |item| item.attempt_ref.call_id) {
            let reported: Vec<AttemptProgress> = positions
                .iter()
                .filter_map(|position| p.get(*position).cloned())
                .collect();
            let given = self.at(shard)?.progress(&reported).await?;
            place(&mut answers, &positions, given)?;
        }
        all_placed(answers)
    }

    async fn cancel(&self, s: CallSelector, c: CancelRequest) -> Result<CancelResult> {
        self.of_slot(slot_of_selector(&s))?.cancel(s, c).await
    }

    async fn call(&self, id: &CallId) -> Result<Option<CallRecord>> {
        self.of_call(id)?.call(id).await
    }

    async fn call_status(&self, id: &CallId) -> Result<Option<CallStatus>> {
        self.of_call(id)?.call_status(id).await
    }

    async fn calls(&self, f: CallFilter, page: Page) -> Result<Paged<CallSummary>> {
        match self.calls_shown_of(f, page, false).await? {
            CallsShown::Complete(paged) => Ok(paged),
            CallsShown::Partial { .. } => Err(BackendError::Internal {
                source: "a listing that is acted on came back partial".into(),
            }),
        }
    }

    async fn calls_shown(&self, f: CallFilter, page: Page) -> Result<CallsShown> {
        self.calls_shown_of(f, page, true).await
    }

    async fn result(&self, id: &CallId) -> Result<Option<StoredResult>> {
        self.of_call(id)?.result(id).await
    }

    async fn branch_results(
        &self,
        id: &CallId,
        excluded: &BTreeSet<String>,
    ) -> Result<Option<Vec<BranchResult>>> {
        self.of_call(id)?.branch_results(id, excluded).await
    }

    async fn dedup_record(&self, op: &OpId, scope: &str, key: &str) -> Result<Option<DedupRecord>> {
        self.of_slot(slot_of_key(key))?
            .dedup_record(op, scope, key)
            .await
    }

    async fn grant(&self, s: &StreamRef, granted_seq: u64, granted_bytes: u64) -> Result<()> {
        self.of_call(&s.call_id)?
            .grant(s, granted_seq, granted_bytes)
            .await
    }

    async fn stream_state(&self, s: &StreamRef) -> Result<StreamState> {
        self.of_call(&s.call_id)?.stream_state(s).await
    }

    async fn append(&self, s: &StreamRef, item: StreamItem) -> Result<AppendResult> {
        self.of_call(&s.call_id)?.append(s, item).await
    }

    async fn read(&self, s: &StreamRef, from_seq: u64, max: u32) -> Result<Vec<StreamItem>> {
        self.of_call(&s.call_id)?.read(s, from_seq, max).await
    }

    async fn streaming_calls_of(&self, node_id: &NodeId) -> Result<Vec<CallId>> {
        let mut calls = BTreeSet::new();
        for shard in self.shards.iter() {
            calls.extend(shard.streaming_calls_of(node_id).await?);
        }
        Ok(calls.into_iter().collect())
    }

    async fn claim_expired(
        &self,
        claim_id: ClaimId,
        kind: ExpiryKind,
        batch: u32,
        claim_ttl: Duration,
    ) -> Result<Vec<Expired>> {
        if self.only_shard() {
            return self
                .home()?
                .claim_expired(claim_id, kind, batch, claim_ttl)
                .await;
        }
        let _making = self.making_claim(&claim_id).await;
        let order = self.visit_order(&claim_id);
        let claim = AnchoredClaim::Expired(kind, claim_id.clone());
        let anchor = self.open_anchor(&claim).await?;
        let suspects = Suspects::of(anchor, self.map.shards()).with(self.holder_of(&claim_id));
        match self
            .held_expired(&order, &claim_id, kind, (batch, claim_ttl), &suspects)
            .await
        {
            Ok(Some((shard, held))) => {
                self.remember_holder(&claim_id, shard);
                self.settle_anchor(&claim, ClaimAnchor::Held(shard)).await;
                return tagged_entries(shard, held);
            }
            Ok(None) => {}
            Err(error) => {
                self.settle_anchor(&claim, anchor).await;
                return Err(error);
            }
        }
        match self
            .claim_expired_in_order(order, &claim_id, kind, batch, claim_ttl)
            .await
        {
            Ok((due, held_on)) => {
                self.settle_anchor(
                    &claim,
                    held_on.map_or(ClaimAnchor::Absent, ClaimAnchor::Held),
                )
                .await;
                Ok(due)
            }
            Err(error) => {
                self.settle_anchor_after(&claim, &error).await;
                Err(error)
            }
        }
    }

    async fn release_expired(&self, kind: ExpiryKind, claim_id: &ClaimId) -> Result<()> {
        for shard in self.shards.iter() {
            shard.release_expired(kind, claim_id).await?;
        }
        Ok(())
    }

    async fn ack_expired(
        &self,
        kind: ExpiryKind,
        claim_id: &ClaimId,
        ids: &[ExpiryId],
    ) -> Result<()> {
        if self.only_shard() {
            return self.home()?.ack_expired(kind, claim_id, ids).await;
        }
        let mut per_shard: std::collections::BTreeMap<ShardIndex, Vec<ExpiryId>> =
            std::collections::BTreeMap::new();
        for id in ids {
            let (shard, inner) = untag(id.as_str())
                .ok_or_else(|| refused(format!("the expiry id {id} is not one a claim gave")))?;
            let inner = ExpiryId::try_from(inner).map_err(|error| {
                refused(format!(
                    "the expiry id {id} is not one a claim gave: {error}"
                ))
            })?;
            self.at(shard).map_err(|error| {
                refused(format!(
                    "the expiry id {id} names a shard there is not: {error}"
                ))
            })?;
            per_shard.entry(shard).or_default().push(inner);
        }
        for (shard, inner_ids) in per_shard {
            self.at(shard)?
                .ack_expired(kind, claim_id, &inner_ids)
                .await?;
        }
        Ok(())
    }

    async fn sweep(&self, kind: SweepKind, batch: u32) -> Result<u64> {
        if batch == 0 {
            return self.home()?.sweep(kind, batch).await;
        }
        let mut deleted = 0_u64;
        let mut most_on_a_shard = 0_u64;
        let mut unreachable_shard = None;
        let first = self.sweep_start.fetch_add(1, Ordering::SeqCst);
        let count = self.shards.len();
        for step in 0..count {
            let left = u64::from(batch).saturating_sub(deleted);
            if left == 0 {
                break;
            }
            let at = first.wrapping_add(step) % count;
            let shard = self.shards.get(at).ok_or_else(|| BackendError::Internal {
                source: "the router has no shard to sweep".into(),
            })?;
            let swept = match shard
                .sweep(kind, u32::try_from(left).unwrap_or(u32::MAX))
                .await
            {
                Ok(swept) => swept,
                Err(error) if matches!(kind, SweepKind::Quotas) && error.proves_not_executed() => {
                    unreachable_shard.get_or_insert(error);
                    continue;
                }
                Err(error) => return Err(error),
            };
            most_on_a_shard = most_on_a_shard.max(swept);
            deleted += swept;
        }
        if matches!(kind, SweepKind::Quotas) && !self.only_shard() {
            let left = u64::from(batch).saturating_sub(deleted);
            match self
                .sweep_slot_holds(u32::try_from(left).unwrap_or(u32::MAX))
                .await
            {
                Ok(given_back) => deleted += given_back,
                Err(error) if deleted == 0 => return Err(error),
                Err(_) => {}
            }
        }
        if deleted == 0
            && let Some(error) = unreachable_shard
        {
            return Err(error);
        }
        // Every shard holds each registration, so the sum would count one lapsed registration once per shard.
        Ok(if matches!(kind, SweepKind::Registrations) {
            most_on_a_shard
        } else {
            deleted
        })
    }

    async fn subscribe(&self, channels: &[Channel]) -> Result<EventStream> {
        if self.only_shard() {
            return self.home()?.subscribe(channels).await;
        }
        let per_shard = self.subscribe_by_shard(channels);
        if per_shard.is_empty() {
            return self.home()?.subscribe(channels).await;
        }
        let mut streams = Vec::with_capacity(per_shard.len());
        for (shard, wanted) in per_shard {
            streams.push(self.at(shard)?.subscribe(&wanted).await?);
        }
        Ok(Box::pin(MergedEvents::new(streams)))
    }

    async fn unsubscribe(&self, channels: &[Channel]) -> Result<()> {
        if self.only_shard() {
            return self.home()?.unsubscribe(channels).await;
        }
        let per_shard = self.subscribe_by_shard(channels);
        if per_shard.is_empty() {
            return self.home()?.unsubscribe(channels).await;
        }
        for (shard, wanted) in per_shard {
            self.at(shard)?.unsubscribe(&wanted).await?;
        }
        Ok(())
    }

    async fn notify(&self, channel: Channel, event: Event) -> Result<()> {
        self.at(notify_shard(self.map, &channel))?
            .notify(channel, event)
            .await
    }

    async fn put_dek(&self, dek: WrappedDek) -> Result<()> {
        self.home()?.put_dek(dek).await
    }

    async fn dek(&self, id: &DekId) -> Result<Option<WrappedDek>> {
        self.home()?.dek(id).await
    }

    async fn append_audit(&self, e: AuditEvent) -> Result<()> {
        self.home()?.append_audit(e).await
    }

    async fn audit(&self, f: AuditFilter, page: Page) -> Result<Paged<AuditEvent>> {
        self.home()?.audit(f, page).await
    }
}
