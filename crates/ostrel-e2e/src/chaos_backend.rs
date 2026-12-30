//! The Backend of a node the harness interferes with: a decorator of the `Backend` port that drops the
//! notifications an [`Interference`] says, holds or fails the calls it says, and forwards everything else.
//!
//! Only the node binary of the harness installs one; the `ostrel` binary composes none.

use std::collections::BTreeSet;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use futures_core::Stream;
use ostrel_backend::types::{
    Admission, AppendResult, AttemptProgress, AttemptResult, AttemptState, AuditEvent, AuditFilter,
    CallFilter, CallRecord, CallSelector, CallStatus, CallSummary, CallsShown, CancelRequest,
    CancelResult, Capabilities, Channel, ClaimId, ClaimRequest, Claimed, ClusterCounts, Completion,
    ContractChanges, ContractDeletion, DedupRecord, Deregistration, DispatchSpec, DispatchedClaim,
    Event, EventStream, Expired, ExpiryId, ExpiryKind, GroupInfo, LeaseState, LocalClaim, NewCall,
    Next, NodeInfo, Page, Paged, PutRevision, RegFilter, RegRenewal, Registration,
    RegistrationInfo, Resolve, Revision, RevisionMeta, RevisionNumber, RevisionWrite, SamplerLease,
    Seq, SessionId, StoredResult, StreamItem, StreamRef, StreamState, SweepKind, Transition,
    WaitAnswer, WaitEntry, WrappedDek,
};
use ostrel_backend::{Backend, BackendError, Result};
use ostrel_gateway_proto::identifiers::{AttemptRef, CallId, ContractPackage, OpId, RegId};
use ostrel_gateway_proto::ostrel::gateway::v1::BranchResult;
use ostrel_values::{DekId, NodeId, Ts};

/// What happens to the traffic between a node and its Backend.
pub trait Interference: Send + Sync {
    /// Whether a notification that reached the node goes on to the parties waiting for it. Notifications are
    /// lossy by design: a party that never hears one finds out at its next poll.
    fn delivers(&self, event: &Event) -> bool;

    /// Whether the consumer of the subscription of a node channel is held: it reads nothing and delivers
    /// nothing, so that the notifications pile up in the subscription's inbox, which drops its oldest when it
    /// is full.
    fn holds_delivery(&self) -> bool {
        false
    }

    /// Says that a subscription holds its delivery back.
    fn held_delivery(&self) {}

    /// Whether the consumer of the subscription of a call channel is held, as [`Self::holds_delivery`] holds that
    /// of a node channel: the parties of the call hear nothing of it until the hold ends.
    fn holds_delivery_of_calls(&self) -> bool {
        false
    }

    /// Says that a subscription of a call channel holds its delivery back.
    fn held_delivery_of_calls(&self) {}

    /// Says that a subscription is given `event`.
    fn reached(&self, _event: &Event) {}

    /// Whether the call of Backend method `method` is held before it reaches the Backend, so that it never
    /// answers. Every method of the port is asked about, once for each call: a node whose call is held is then
    /// killed by the scenario, as a node dies mid-step, or the scenario goes on with the calls that follow.
    fn holds(&self, method: &'static str) -> bool;

    /// Whether the call of Backend method `method` fails without reaching the Backend: it answers an ambiguous
    /// error, as a call whose answer was lost does, and the Backend applied nothing. Every method of the port is
    /// asked about, once for each call, after the holds and pauses.
    fn fails(&self, _method: &'static str) -> bool {
        false
    }

    /// The name of the pause that holds this call of `method`, if one does: a paused call goes on to the Backend
    /// once [`Self::still_paused`] says its pause ended, where a held call never does.
    fn pauses(&self, _method: &'static str) -> Option<String> {
        None
    }

    /// Whether the pause `pause` still holds its call.
    fn still_paused(&self, _pause: &str) -> bool {
        false
    }

    /// Notified when a pause ended: a paused call looks at [`Self::still_paused`] again when it is, and at
    /// no other time.
    fn pause_ended(&self) -> Arc<tokio::sync::Notify> {
        Arc::new(tokio::sync::Notify::new())
    }

    /// Whether the gate on the reaper claims of `kind` stands: the answer of the first claim of an id that
    /// returns entries is lost, and the repeats of that id never reach the Backend, until the scenario opens
    /// the gate.
    fn holds_claims(&self, kind: ExpiryKind) -> bool;

    /// Says that a claim of `kind` that returned `entries` entries was applied and its answer lost.
    fn lost_claim(&self, kind: ExpiryKind, entries: usize);
}

/// A Backend that interferes as its [`Interference`] says.
pub struct ChaosBackend {
    inner: Box<dyn Backend>,
    interference: Arc<dyn Interference>,
    /// The claims whose answer the gate lost, which it then holds the repeats of.
    lost: Mutex<BTreeSet<(ExpiryKind, ClaimId)>>,
}

impl ChaosBackend {
    pub fn new(inner: Box<dyn Backend>, interference: Arc<dyn Interference>) -> Self {
        Self {
            inner,
            interference,
            lost: Mutex::new(BTreeSet::new()),
        }
    }

    /// Never returns while the interference holds the calls of `method`, and answers an ambiguous error for the
    /// call it fails, which the Backend never saw.
    ///
    /// A call the interference pauses goes on once its pause ended, which it learns from the notice of
    /// [`Interference::pause_ended`] and from nothing else; the notice is registered before the pause is looked
    /// at, so an end announced in between is not lost.
    async fn gate(&self, method: &'static str) -> Result<()> {
        if self.interference.holds(method) {
            std::future::pending::<()>().await;
        }
        if let Some(pause) = self.interference.pauses(method) {
            let ended = self.interference.pause_ended();
            loop {
                let notified = ended.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if !self.interference.still_paused(&pause) {
                    break;
                }
                notified.await;
            }
        }
        if self.interference.fails(method) {
            return Err(BackendError::Ambiguous {
                source: format!("the harness failed the call of `{method}`").into(),
            });
        }
        Ok(())
    }

    fn lost_claims(&self) -> std::sync::MutexGuard<'_, BTreeSet<(ExpiryKind, ClaimId)>> {
        self.lost.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// How often a held subscription looks again whether its delivery is still held. It decides when a release is
/// noticed, never what is delivered.
const HELD_LOOKS_AGAIN: Duration = Duration::from_millis(20);

/// The subscriptions whose delivery a hold can stop: of nothing but one channel of these.
#[derive(Debug, Clone, Copy)]
enum Holdable {
    /// A node channel, the one a node reads the stop notices of its Sessions from.
    NodeChannel,
    /// A call channel, the one the parties of a call watch it through.
    CallChannel,
}

impl Holdable {
    fn of(channels: &[Channel]) -> Option<Self> {
        match channels {
            [Channel::Node(_)] => Some(Self::NodeChannel),
            [Channel::Call(_)] => Some(Self::CallChannel),
            _ => None,
        }
    }
}

/// A subscription without the notifications the interference drops, which reports what it delivers. The subscription
/// of nothing but a node channel, or of nothing but a call channel, can also have its delivery held.
struct Filtered {
    events: EventStream,
    interference: Arc<dyn Interference>,
    holdable: Option<Holdable>,
    said_held: bool,
    looking_again: Option<Pin<Box<tokio::time::Sleep>>>,
}

impl Filtered {
    fn new(events: EventStream, interference: Arc<dyn Interference>, channels: &[Channel]) -> Self {
        Self {
            events,
            interference,
            holdable: Holdable::of(channels),
            said_held: false,
            looking_again: None,
        }
    }

    fn held(&self) -> bool {
        match self.holdable {
            Some(Holdable::NodeChannel) => self.interference.holds_delivery(),
            Some(Holdable::CallChannel) => self.interference.holds_delivery_of_calls(),
            None => false,
        }
    }

    fn say_held(&self) {
        match self.holdable {
            Some(Holdable::NodeChannel) => self.interference.held_delivery(),
            Some(Holdable::CallChannel) => self.interference.held_delivery_of_calls(),
            None => {}
        }
    }

    /// Polls again after [`HELD_LOOKS_AGAIN`], which is how a release is noticed: the inbox is not polled while the
    /// delivery is held, so nothing else wakes the subscription.
    fn look_again_later(&mut self, cx: &mut Context<'_>) {
        loop {
            let sleeping = self
                .looking_again
                .get_or_insert_with(|| Box::pin(tokio::time::sleep(HELD_LOOKS_AGAIN)));
            if sleeping.as_mut().poll(cx).is_pending() {
                return;
            }
            self.looking_again = None;
        }
    }
}

impl Stream for Filtered {
    type Item = Event;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Event>> {
        loop {
            if self.held() {
                if !self.said_held {
                    self.said_held = true;
                    self.say_held();
                }
                self.look_again_later(cx);
                return Poll::Pending;
            }
            self.said_held = false;
            self.looking_again = None;
            match self.events.as_mut().poll_next(cx) {
                Poll::Ready(Some(event)) if !self.interference.delivers(&event) => {}
                Poll::Ready(Some(event)) => {
                    self.interference.reached(&event);
                    return Poll::Ready(Some(event));
                }
                polled @ (Poll::Ready(None) | Poll::Pending) => return polled,
            }
        }
    }
}

#[async_trait::async_trait]
impl Backend for ChaosBackend {
    fn capabilities(&self) -> &Capabilities {
        self.inner.capabilities()
    }

    async fn now(&self) -> Result<Ts> {
        self.gate("now").await?;
        self.inner.now().await
    }

    async fn layout_version(&self) -> Result<Option<u32>> {
        self.gate("layout_version").await?;
        self.inner.layout_version().await
    }

    async fn migrate(&self, to: u32) -> Result<()> {
        self.gate("migrate").await?;
        self.inner.migrate(to).await
    }

    async fn put_revision(&self, w: RevisionWrite, expect_seq: Seq) -> Result<PutRevision> {
        self.gate("put_revision").await?;
        self.inner.put_revision(w, expect_seq).await
    }

    async fn delete_contract(
        &self,
        package: &ContractPackage,
        expect_seq: Seq,
        ops: &BTreeSet<OpId>,
    ) -> Result<ContractDeletion> {
        self.gate("delete_contract").await?;
        self.inner.delete_contract(package, expect_seq, ops).await
    }

    async fn contracts(&self, since: Seq) -> Result<ContractChanges> {
        self.gate("contracts").await?;
        self.inner.contracts(since).await
    }

    async fn revision(
        &self,
        package: &ContractPackage,
        rev: RevisionNumber,
    ) -> Result<Option<Revision>> {
        self.gate("revision").await?;
        self.inner.revision(package, rev).await
    }

    async fn revisions(&self, package: &ContractPackage) -> Result<Vec<RevisionMeta>> {
        self.gate("revisions").await?;
        self.inner.revisions(package).await
    }

    async fn node_heartbeat(&self, node: &NodeInfo, ttl: Duration) -> Result<()> {
        self.gate("node_heartbeat").await?;
        self.inner.node_heartbeat(node, ttl).await
    }

    async fn node_leave(&self, node_id: &NodeId) -> Result<()> {
        self.gate("node_leave").await?;
        self.inner.node_leave(node_id).await
    }

    async fn nodes(&self) -> Result<Vec<NodeInfo>> {
        self.gate("nodes").await?;
        self.inner.nodes().await
    }

    async fn acquire_sampler(&self, node: &NodeId, ttl: Duration) -> Result<SamplerLease> {
        self.gate("acquire_sampler").await?;
        self.inner.acquire_sampler(node, ttl).await
    }

    async fn release_sampler(&self, node: &NodeId) -> Result<()> {
        self.gate("release_sampler").await?;
        self.inner.release_sampler(node).await
    }

    async fn cluster_counts(&self) -> Result<ClusterCounts> {
        self.gate("cluster_counts").await?;
        self.inner.cluster_counts().await
    }

    async fn register(&self, r: Registration) -> Result<RegId> {
        self.gate("register").await?;
        self.inner.register(r).await
    }

    async fn renew(&self, session: &SessionId, regs: &[RegRenewal]) -> Result<Vec<LeaseState>> {
        self.gate("renew").await?;
        self.inner.renew(session, regs).await
    }

    async fn deregister(&self, reg_id: &RegId) -> Result<Deregistration> {
        self.gate("deregister").await?;
        self.inner.deregister(reg_id).await
    }

    async fn members(&self, op: &OpId, asker: &NodeId) -> Result<Vec<GroupInfo>> {
        self.gate("members").await?;
        self.inner.members(op, asker).await
    }

    async fn registrations(&self, f: RegFilter, page: Page) -> Result<Paged<RegistrationInfo>> {
        self.gate("registrations").await?;
        self.inner.registrations(f, page).await
    }

    async fn admit(&self, c: NewCall) -> Result<Admission> {
        self.gate("admit").await?;
        self.inner.admit(c).await
    }

    async fn wait(&self, entries: &[WaitEntry]) -> Result<Vec<WaitAnswer>> {
        self.gate("wait").await?;
        self.inner.wait(entries).await
    }

    async fn dispatch(&self, call: &CallId, d: DispatchSpec) -> Result<Transition> {
        self.gate("dispatch").await?;
        self.inner.dispatch(call, d).await
    }

    async fn dispatch_and_claim(
        &self,
        call: &CallId,
        d: DispatchSpec,
        claim: LocalClaim,
    ) -> Result<DispatchedClaim> {
        self.gate("dispatch_and_claim").await?;
        self.inner.dispatch_and_claim(call, d, claim).await
    }

    async fn claim_invocations(&self, c: ClaimRequest) -> Result<Claimed> {
        self.gate("claim_invocations").await?;
        let claimed = self.inner.claim_invocations(c).await;
        self.gate(crate::interference::CLAIM_ANSWER).await?;
        claimed
    }

    async fn complete(&self, a: &AttemptRef, r: AttemptResult, next: Next) -> Result<Completion> {
        self.gate("complete").await?;
        self.inner.complete(a, r, next).await
    }

    async fn resolve(&self, r: Resolve) -> Result<Transition> {
        self.gate("resolve").await?;
        self.inner.resolve(r).await
    }

    async fn progress(&self, p: &[AttemptProgress]) -> Result<Vec<AttemptState>> {
        self.gate("progress").await?;
        self.inner.progress(p).await
    }

    async fn cancel(&self, s: CallSelector, c: CancelRequest) -> Result<CancelResult> {
        self.gate("cancel").await?;
        self.inner.cancel(s, c).await
    }

    async fn call(&self, id: &CallId) -> Result<Option<CallRecord>> {
        self.gate("call").await?;
        self.inner.call(id).await
    }

    async fn call_status(&self, id: &CallId) -> Result<Option<CallStatus>> {
        self.gate("call_status").await?;
        self.inner.call_status(id).await
    }

    async fn calls(&self, f: CallFilter, page: Page) -> Result<Paged<CallSummary>> {
        self.gate("calls").await?;
        self.inner.calls(f, page).await
    }

    async fn calls_shown(&self, f: CallFilter, page: Page) -> Result<CallsShown> {
        self.gate("calls").await?;
        self.inner.calls_shown(f, page).await
    }

    async fn result(&self, id: &CallId) -> Result<Option<StoredResult>> {
        self.gate("result").await?;
        self.inner.result(id).await
    }

    async fn branch_results(
        &self,
        id: &CallId,
        excluded: &BTreeSet<String>,
    ) -> Result<Option<Vec<BranchResult>>> {
        self.gate("branch_results").await?;
        self.inner.branch_results(id, excluded).await
    }

    async fn dedup_record(&self, op: &OpId, scope: &str, key: &str) -> Result<Option<DedupRecord>> {
        self.gate("dedup_record").await?;
        self.inner.dedup_record(op, scope, key).await
    }

    async fn grant(&self, s: &StreamRef, granted_seq: u64, granted_bytes: u64) -> Result<()> {
        self.gate("grant").await?;
        self.inner.grant(s, granted_seq, granted_bytes).await
    }

    async fn stream_state(&self, s: &StreamRef) -> Result<StreamState> {
        self.gate("stream_state").await?;
        self.inner.stream_state(s).await
    }

    async fn append(&self, s: &StreamRef, item: StreamItem) -> Result<AppendResult> {
        self.gate("append").await?;
        self.inner.append(s, item).await
    }

    async fn streaming_calls_of(&self, node_id: &NodeId) -> Result<Vec<CallId>> {
        self.gate("streaming_calls_of").await?;
        self.inner.streaming_calls_of(node_id).await
    }

    async fn read(&self, s: &StreamRef, from_seq: u64, max: u32) -> Result<Vec<StreamItem>> {
        self.gate("read").await?;
        self.inner.read(s, from_seq, max).await
    }

    async fn claim_expired(
        &self,
        claim_id: ClaimId,
        kind: ExpiryKind,
        batch: u32,
        claim_ttl: Duration,
    ) -> Result<Vec<Expired>> {
        self.gate("claim_expired").await?;
        let lost_before = self.lost_claims().contains(&(kind, claim_id.clone()));
        if lost_before && self.interference.holds_claims(kind) {
            return Err(BackendError::NotExecuted {
                source: "the repeat of a claim whose answer was lost is held back".into(),
            });
        }
        let claimed = self
            .inner
            .claim_expired(claim_id.clone(), kind, batch, claim_ttl)
            .await;
        if !lost_before
            && let Ok(entries) = &claimed
            && !entries.is_empty()
            && self.interference.holds_claims(kind)
        {
            self.interference.lost_claim(kind, entries.len());
            self.lost_claims().insert((kind, claim_id));
            return Err(BackendError::Ambiguous {
                source: "the answer of the claim was lost".into(),
            });
        }
        claimed
    }

    async fn release_expired(&self, kind: ExpiryKind, claim_id: &ClaimId) -> Result<()> {
        self.gate("release_expired").await?;
        self.inner.release_expired(kind, claim_id).await
    }

    async fn ack_expired(
        &self,
        kind: ExpiryKind,
        claim_id: &ClaimId,
        ids: &[ExpiryId],
    ) -> Result<()> {
        self.gate("ack_expired").await?;
        self.inner.ack_expired(kind, claim_id, ids).await
    }

    async fn sweep(&self, kind: SweepKind, batch: u32) -> Result<u64> {
        self.gate("sweep").await?;
        self.inner.sweep(kind, batch).await
    }

    async fn subscribe(&self, channels: &[Channel]) -> Result<EventStream> {
        self.gate("subscribe").await?;
        let events = self.inner.subscribe(channels).await?;
        Ok(Box::pin(Filtered::new(
            events,
            Arc::clone(&self.interference),
            channels,
        )))
    }

    async fn unsubscribe(&self, channels: &[Channel]) -> Result<()> {
        self.gate("unsubscribe").await?;
        self.inner.unsubscribe(channels).await
    }

    async fn notify(&self, channel: Channel, event: Event) -> Result<()> {
        self.gate("notify").await?;
        self.inner.notify(channel, event).await
    }

    async fn put_dek(&self, dek: WrappedDek) -> Result<()> {
        self.gate("put_dek").await?;
        self.inner.put_dek(dek).await
    }

    async fn dek(&self, id: &DekId) -> Result<Option<WrappedDek>> {
        self.gate("dek").await?;
        self.inner.dek(id).await
    }

    async fn append_audit(&self, e: AuditEvent) -> Result<()> {
        self.gate("append_audit").await?;
        self.inner.append_audit(e).await
    }

    async fn audit(&self, f: AuditFilter, page: Page) -> Result<Paged<AuditEvent>> {
        self.gate("audit").await?;
        self.inner.audit(f, page).await
    }
}

#[cfg(test)]
#[path = "chaos_backend_test.rs"]
mod chaos_backend_test;
