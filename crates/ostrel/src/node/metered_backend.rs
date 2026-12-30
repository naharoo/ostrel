//! The Backend of a node as the node's metrics see it: every method call is timed and counted by method and
//! by the kind of its failure, and the ends that a transition made, which its answer names, are measured.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use ostrel_backend::types::{
    Admission, AppendResult, AttemptProgress, AttemptResult, AttemptState, AuditEvent, AuditFilter,
    CallFilter, CallRecord, CallSelector, CallStatus, CallSummary, CallsShown, CancelRequest,
    CancelResult, Capabilities, Channel, ClaimId, ClaimRequest, Claimed, ClusterCounts, Completion,
    ContractChanges, ContractDeletion, DedupRecord, Deregistration, DispatchSpec, DispatchedClaim,
    Event, EventStream, Expired, ExpiryId, ExpiryKind, GroupInfo, LeaseState, LocalClaim, Moved,
    NewCall, Next, NodeInfo, Page, Paged, PutRevision, RegFilter, RegRenewal, Registration,
    RegistrationInfo, Resolve, ResolveTarget, Revision, RevisionMeta, RevisionNumber,
    RevisionWrite, SamplerLease, Seq, SessionId, StoredResult, StreamItem, StreamRef, StreamState,
    SweepKind, Transition, WaitAnswer, WaitEntry, WrappedDek,
};
use ostrel_backend::{Backend, Result};
use ostrel_core::metrics::Metrics;
use ostrel_core::node_clock::{BackendTimeOutOfRange, NodeClock};
use ostrel_core::observation::{
    measure_moved, moved_by_cancel, moved_by_completion, moved_by_transition,
};
use ostrel_core::spans::{EndedSpans, SpanDetail};
use ostrel_gateway_proto::identifiers::{AttemptRef, CallId, ContractPackage, OpId, RegId};
use ostrel_gateway_proto::ostrel::gateway::v1::BranchResult;
use ostrel_values::{DekId, NodeId, Ts};
use tokio::time::Instant;

use crate::telemetry::node_spans::NodeSpans;

/// A Backend that measures what passes through it.
pub struct MeteredBackend {
    inner: &'static dyn Backend,
    clock: &'static NodeClock,
    metrics: Arc<Metrics>,
    spans: Option<EndedSpans>,
}

impl MeteredBackend {
    /// `clock` dates the end of a call, in Backend time.
    pub fn new(
        inner: &'static dyn Backend,
        clock: &'static NodeClock,
        metrics: Arc<Metrics>,
    ) -> Self {
        Self {
            inner,
            clock,
            metrics,
            spans: None,
        }
    }

    /// The call and attempt spans of the ends this Backend answers are described to `spans`.
    #[must_use]
    pub fn describing_ends_by(mut self, spans: EndedSpans) -> Self {
        self.spans = Some(spans);
        self
    }

    /// The call and attempt spans of the ends this Backend answers are described to `spans`, if the node
    /// exports any: a node that does not never reads the record of a call that ended.
    #[must_use]
    pub fn describing_ends_of(self, spans: &NodeSpans, detail: SpanDetail) -> Self {
        match spans.ended(detail) {
            Some(ended) => self.describing_ends_by(ended),
            None => self,
        }
    }

    #[cfg(test)]
    fn describes_ends(&self) -> bool {
        self.spans.is_some()
    }

    /// Runs `call`, which is a call of the Backend method `method`, and records how long it took and why it
    /// failed, if it did.
    async fn measured<T>(
        &self,
        method: &'static str,
        call: impl Future<Output = Result<T>>,
    ) -> Result<T> {
        measured_by(&self.metrics, method, call).await
    }

    /// Describes the spans of the end `moved` made, in a unit of its own that the answer does not wait for: it
    /// reads the record of the call, as a Backend request like the others, and hands the spans to the sink.
    fn describe_ends_of(
        &self,
        moved: &Moved,
        call_id: &CallId,
        answered_at: Result<Ts, BackendTimeOutOfRange>,
    ) {
        let Some(spans) = &self.spans else {
            return;
        };
        let Some(room) = spans.start(moved) else {
            return;
        };
        let (spans, metrics, inner) = (spans.clone(), Arc::clone(&self.metrics), self.inner);
        let (moved, call_id) = (moved.clone(), *call_id);
        tokio::spawn(async move {
            let mut room = room;
            match measured_by(&metrics, "call", inner.call(&call_id)).await {
                Ok(Some(record)) => {
                    let record = spans.opened(record).await;
                    room.describing(|| spans.describe(&call_id, &record, &moved, answered_at));
                }
                Ok(None) => {}
                Err(error) => {
                    tracing::warn!(%error, %call_id, "the record of a call that ended could not be read; its spans are not described");
                }
            }
        });
    }

    /// Measures the ends the move a transition answered made of attempts and of its call. A transition that made
    /// no move, or found its change made already, measures nothing.
    fn measure_moved_by(&self, moved: Option<&Moved>, call_id: &CallId) {
        let Some(moved) = moved else {
            return;
        };
        let answered_at = self.clock.backend_now();
        self.describe_ends_of(moved, call_id, answered_at);
        let measured = measure_moved(moved, answered_at);
        for ended in &measured.attempts {
            self.metrics.attempt_ended(ended);
        }
        if let Some(finished) = &measured.call {
            self.metrics.call_finished(finished);
        }
        if let Some(retried) = &measured.retried {
            self.metrics.retried(retried);
        }
        if let Some(redelivered) = &measured.redelivered {
            self.metrics.redelivered(redelivered);
        }
        for why in &measured.unmeasured {
            tracing::warn!(%why, %call_id, "the end of a call was not measured");
        }
    }

    async fn complete_measured(
        &self,
        attempt: &AttemptRef,
        result: AttemptResult,
        next: Next,
    ) -> Result<Completion> {
        let completion = self
            .measured("complete", self.inner.complete(attempt, result, next))
            .await?;
        self.measure_moved_by(moved_by_completion(&completion), &attempt.call_id);
        Ok(completion)
    }

    async fn resolve_measured(&self, resolve: Resolve) -> Result<Transition> {
        let call_id = match &resolve.target {
            ResolveTarget::Attempt(attempt) => attempt.call_id,
            ResolveTarget::Branch { call_id, .. }
            | ResolveTarget::Call(call_id)
            | ResolveTarget::Unclaimed { call_id, .. } => *call_id,
        };
        let transition = self
            .measured("resolve", self.inner.resolve(resolve))
            .await?;
        self.measure_moved_by(moved_by_transition(&transition), &call_id);
        Ok(transition)
    }

    async fn cancel_measured(
        &self,
        selector: CallSelector,
        request: CancelRequest,
    ) -> Result<CancelResult> {
        let cancelled = self
            .measured("cancel", self.inner.cancel(selector, request))
            .await?;
        if let Some((call_id, moved)) = moved_by_cancel(&cancelled) {
            self.measure_moved_by(Some(moved), call_id);
        }
        Ok(cancelled)
    }
}

/// Runs `call`, which is a call of the Backend method `method`, and records how long it took and why it failed,
/// if it did.
async fn measured_by<T>(
    metrics: &Metrics,
    method: &'static str,
    call: impl Future<Output = Result<T>>,
) -> Result<T> {
    let started = Instant::now();
    let answered = call.await;
    metrics.backend_request("all", method, started.elapsed(), answered.as_ref().err());
    answered
}

#[async_trait::async_trait]
impl Backend for MeteredBackend {
    fn capabilities(&self) -> &Capabilities {
        self.inner.capabilities()
    }

    async fn now(&self) -> Result<Ts> {
        self.measured("now", self.inner.now()).await
    }

    async fn layout_version(&self) -> Result<Option<u32>> {
        self.measured("layout_version", self.inner.layout_version())
            .await
    }

    async fn migrate(&self, to: u32) -> Result<()> {
        self.measured("migrate", self.inner.migrate(to)).await
    }

    async fn put_revision(&self, w: RevisionWrite, expect_seq: Seq) -> Result<PutRevision> {
        self.measured("put_revision", self.inner.put_revision(w, expect_seq))
            .await
    }

    async fn delete_contract(
        &self,
        package: &ContractPackage,
        expect_seq: Seq,
        ops: &BTreeSet<OpId>,
    ) -> Result<ContractDeletion> {
        self.measured(
            "delete_contract",
            self.inner.delete_contract(package, expect_seq, ops),
        )
        .await
    }

    async fn contracts(&self, since: Seq) -> Result<ContractChanges> {
        self.measured("contracts", self.inner.contracts(since))
            .await
    }

    async fn revision(
        &self,
        package: &ContractPackage,
        rev: RevisionNumber,
    ) -> Result<Option<Revision>> {
        self.measured("revision", self.inner.revision(package, rev))
            .await
    }

    async fn revisions(&self, package: &ContractPackage) -> Result<Vec<RevisionMeta>> {
        self.measured("revisions", self.inner.revisions(package))
            .await
    }

    async fn node_heartbeat(&self, node: &NodeInfo, ttl: Duration) -> Result<()> {
        self.measured("node_heartbeat", self.inner.node_heartbeat(node, ttl))
            .await
    }

    async fn node_leave(&self, node_id: &NodeId) -> Result<()> {
        self.measured("node_leave", self.inner.node_leave(node_id))
            .await
    }

    async fn nodes(&self) -> Result<Vec<NodeInfo>> {
        self.measured("nodes", self.inner.nodes()).await
    }

    async fn acquire_sampler(&self, node: &NodeId, ttl: Duration) -> Result<SamplerLease> {
        self.measured("acquire_sampler", self.inner.acquire_sampler(node, ttl))
            .await
    }

    async fn release_sampler(&self, node: &NodeId) -> Result<()> {
        self.measured("release_sampler", self.inner.release_sampler(node))
            .await
    }

    async fn cluster_counts(&self) -> Result<ClusterCounts> {
        self.measured("cluster_counts", self.inner.cluster_counts())
            .await
    }

    async fn register(&self, r: Registration) -> Result<RegId> {
        self.measured("register", self.inner.register(r)).await
    }

    async fn renew(&self, session: &SessionId, regs: &[RegRenewal]) -> Result<Vec<LeaseState>> {
        self.measured("renew", self.inner.renew(session, regs))
            .await
    }

    async fn deregister(&self, reg_id: &RegId) -> Result<Deregistration> {
        self.measured("deregister", self.inner.deregister(reg_id))
            .await
    }

    async fn members(&self, op: &OpId, asker: &NodeId) -> Result<Vec<GroupInfo>> {
        self.measured("members", self.inner.members(op, asker))
            .await
    }

    async fn registrations(&self, f: RegFilter, page: Page) -> Result<Paged<RegistrationInfo>> {
        self.measured("registrations", self.inner.registrations(f, page))
            .await
    }

    async fn admit(&self, c: NewCall) -> Result<Admission> {
        self.measured("admit", self.inner.admit(c)).await
    }

    async fn wait(&self, entries: &[WaitEntry]) -> Result<Vec<WaitAnswer>> {
        self.measured("wait", self.inner.wait(entries)).await
    }

    async fn dispatch(&self, call: &CallId, d: DispatchSpec) -> Result<Transition> {
        self.measured("dispatch", self.inner.dispatch(call, d))
            .await
    }

    async fn dispatch_and_claim(
        &self,
        call: &CallId,
        d: DispatchSpec,
        claim: LocalClaim,
    ) -> Result<DispatchedClaim> {
        self.measured(
            "dispatch_and_claim",
            self.inner.dispatch_and_claim(call, d, claim),
        )
        .await
    }

    async fn claim_invocations(&self, c: ClaimRequest) -> Result<Claimed> {
        self.measured("claim_invocations", self.inner.claim_invocations(c))
            .await
    }

    async fn complete(&self, a: &AttemptRef, r: AttemptResult, next: Next) -> Result<Completion> {
        self.complete_measured(a, r, next).await
    }

    async fn resolve(&self, r: Resolve) -> Result<Transition> {
        self.resolve_measured(r).await
    }

    async fn progress(&self, p: &[AttemptProgress]) -> Result<Vec<AttemptState>> {
        self.measured("progress", self.inner.progress(p)).await
    }

    async fn cancel(&self, s: CallSelector, c: CancelRequest) -> Result<CancelResult> {
        self.cancel_measured(s, c).await
    }

    async fn call(&self, id: &CallId) -> Result<Option<CallRecord>> {
        self.measured("call", self.inner.call(id)).await
    }

    async fn call_status(&self, id: &CallId) -> Result<Option<CallStatus>> {
        self.measured("call_status", self.inner.call_status(id))
            .await
    }

    async fn calls(&self, f: CallFilter, page: Page) -> Result<Paged<CallSummary>> {
        self.measured("calls", self.inner.calls(f, page)).await
    }

    async fn calls_shown(&self, f: CallFilter, page: Page) -> Result<CallsShown> {
        self.measured("calls", self.inner.calls_shown(f, page))
            .await
    }

    async fn result(&self, id: &CallId) -> Result<Option<StoredResult>> {
        self.measured("result", self.inner.result(id)).await
    }

    async fn branch_results(
        &self,
        id: &CallId,
        excluded: &BTreeSet<String>,
    ) -> Result<Option<Vec<BranchResult>>> {
        self.measured("branch_results", self.inner.branch_results(id, excluded))
            .await
    }

    async fn dedup_record(&self, op: &OpId, scope: &str, key: &str) -> Result<Option<DedupRecord>> {
        self.measured("dedup_record", self.inner.dedup_record(op, scope, key))
            .await
    }

    async fn grant(&self, s: &StreamRef, granted_seq: u64, granted_bytes: u64) -> Result<()> {
        self.measured("grant", self.inner.grant(s, granted_seq, granted_bytes))
            .await
    }

    async fn stream_state(&self, s: &StreamRef) -> Result<StreamState> {
        self.measured("stream_state", self.inner.stream_state(s))
            .await
    }

    async fn append(&self, s: &StreamRef, item: StreamItem) -> Result<AppendResult> {
        self.measured("append", self.inner.append(s, item)).await
    }

    async fn streaming_calls_of(&self, node_id: &NodeId) -> Result<Vec<CallId>> {
        self.measured("streaming_calls_of", self.inner.streaming_calls_of(node_id))
            .await
    }

    async fn read(&self, s: &StreamRef, from_seq: u64, max: u32) -> Result<Vec<StreamItem>> {
        self.measured("read", self.inner.read(s, from_seq, max))
            .await
    }

    async fn claim_expired(
        &self,
        claim_id: ClaimId,
        kind: ExpiryKind,
        batch: u32,
        claim_ttl: Duration,
    ) -> Result<Vec<Expired>> {
        let claimed = self
            .measured(
                "claim_expired",
                self.inner.claim_expired(claim_id, kind, batch, claim_ttl),
            )
            .await?;
        self.metrics.reaper_claimed(kind, claimed.len());
        Ok(claimed)
    }

    async fn release_expired(&self, kind: ExpiryKind, claim_id: &ClaimId) -> Result<()> {
        self.measured(
            "release_expired",
            self.inner.release_expired(kind, claim_id),
        )
        .await
    }

    async fn ack_expired(
        &self,
        kind: ExpiryKind,
        claim_id: &ClaimId,
        ids: &[ExpiryId],
    ) -> Result<()> {
        self.measured("ack_expired", self.inner.ack_expired(kind, claim_id, ids))
            .await
    }

    async fn sweep(&self, kind: SweepKind, batch: u32) -> Result<u64> {
        let swept = self
            .measured("sweep", self.inner.sweep(kind, batch))
            .await?;
        self.metrics.sweeper_pass_began(kind);
        Ok(swept)
    }

    async fn subscribe(&self, channels: &[Channel]) -> Result<EventStream> {
        self.measured("subscribe", self.inner.subscribe(channels))
            .await
    }

    async fn unsubscribe(&self, channels: &[Channel]) -> Result<()> {
        self.measured("unsubscribe", self.inner.unsubscribe(channels))
            .await
    }

    async fn notify(&self, channel: Channel, event: Event) -> Result<()> {
        self.measured("notify", self.inner.notify(channel, event))
            .await
    }

    async fn put_dek(&self, dek: WrappedDek) -> Result<()> {
        self.measured("put_dek", self.inner.put_dek(dek)).await
    }

    async fn dek(&self, id: &DekId) -> Result<Option<WrappedDek>> {
        self.measured("dek", self.inner.dek(id)).await
    }

    async fn append_audit(&self, e: AuditEvent) -> Result<()> {
        self.measured("append_audit", self.inner.append_audit(e))
            .await
    }

    async fn audit(&self, f: AuditFilter, page: Page) -> Result<Paged<AuditEvent>> {
        self.measured("audit", self.inner.audit(f, page)).await
    }
}

#[cfg(test)]
#[path = "metered_backend_test.rs"]
mod metered_backend_test;
