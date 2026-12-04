//! A Backend fake for the core's unit tests, by maintainer decision: the core may not depend on a Backend adapter,
//! even as a dev-dependency.
//!
//! It implements only what admission and dispatch need, as the port documents it: `now` from its own
//! `ManualClock`, the contract reads (`contracts`, `revision`) over revisions the test stores, `admit` with the
//! replay and conflict rules of the conformance suite (F17, F72, F115), the membership a test sets, and the
//! transitions of a unicast call without retries — `dispatch`, `resolve` of a pre-claim outcome and of a queue
//! expiry, `call` and `ack_expired`. It keeps the `Dispatch` and `CallDeadline` expiry entries of an admitted
//! call, which the transition out of `ADMITTED` removes. Scripted replies make the next calls fail the way
//! networks do or answer `Stale`. It records every method called, in order. Every other method fails loudly.
//!
//! It can drift from the real Backends; the conformance suite is what keeps those honest.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::future;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use ostrel_backend::types::{
    Admission, AppendResult, AttemptProgress, AttemptResult, AttemptState, AuditEvent, AuditFilter,
    BranchRecord, CallFilter, CallRecord, CallSelector, CallState, CallSummary, CancelRequest,
    CancelResult, Capabilities, Channel, ClaimRequest, Completion, ContractChange, ContractChanges,
    DedupRecord, DispatchSpec, Event, EventStream, Expired, ExpiryId, ExpiryKind, ExpirySubject,
    GroupInfo, Invocation, LeaseState, NewCall, Next, NodeInfo, Page, Paged, PutRevision,
    RegFilter, RegRenewal, Registration, RegistrationInfo, Resolve, ResolveReason, ResolveTarget,
    Revision, RevisionMeta, RevisionNumber, RevisionWrite, Seq, SessionId, StoredResult,
    StreamItem, StreamRef, StreamState, SweepKind, Target, Transition, WrappedDek,
};
use ostrel_backend::{Backend, BackendError, Clock, ManualClock, Result};
use ostrel_proto::ostrel::gateway::v1::Outcome;

#[cfg(test)]
#[path = "test_backend_test.rs"]
mod test_backend_test;
use ostrel_proto::identifiers::{
    AttemptNumber, AttemptRef, Branch, CallId, ContractPackage, DekId, NodeId, OpId, RegId, Ts,
};

const CAPABILITIES: Capabilities = Capabilities {
    native_expiry: false,
    notifications: false,
    durable: false,
    multi_node: false,
    max_value_bytes: 1024 * 1024,
};

/// A method the fake received, with the arguments the tests look at.
#[derive(Debug, Clone, PartialEq)]
#[expect(
    clippy::large_enum_variant,
    reason = "the recorded calls carry what the tests look at, one variant per method"
)]
pub(crate) enum FakeCall {
    Now,
    Contracts {
        since: Seq,
    },
    Revision {
        package: ContractPackage,
        rev: RevisionNumber,
    },
    Admit(NewCall),
    Members {
        op: OpId,
    },
    Dispatch {
        call_id: CallId,
        spec: DispatchSpec,
    },
    Resolve(Resolve),
    Call {
        call_id: CallId,
    },
    AckExpired {
        kind: ExpiryKind,
        ids: Vec<ExpiryId>,
    },
    /// A method the fake does not implement.
    Refused(&'static str),
}

/// How the fake answers one `admit`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum AdmitReply {
    /// Fails as never sent: nothing is admitted.
    NotExecuted,
    /// Fails as a lost reply; `executed` says whether the call was admitted before the reply was lost.
    Ambiguous { executed: bool },
    /// Never answers: nothing is admitted.
    NoAnswer,
    /// Answers with this admission instead of admitting.
    Answer(Admission),
}

/// How the fake answers one call of a precondition-checked transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TransitionReply {
    /// The call, branch or attempt has moved on: nothing changes.
    Stale,
    /// Fails as never sent.
    NotExecuted,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum FakeFailure {
    #[error("the fake Backend does not implement {method}")]
    NotImplemented { method: &'static str },
    #[error("scripted network failure")]
    Scripted,
}

/// A call the fake admitted, with the state its transitions move it through.
#[derive(Debug, Clone, PartialEq)]
struct StoredCall {
    call: NewCall,
    admitted_at: Ts,
    state: CallState,
    current_attempt: AttemptNumber,
    outcome: Option<Outcome>,
}

#[derive(Default)]
struct FakeState {
    calls: Vec<FakeCall>,
    seq: Seq,
    /// Every stored revision of each contract, oldest first, with the change sequence of its contract.
    contracts: BTreeMap<ContractPackage, (Seq, Vec<Revision>)>,
    admitted: BTreeMap<CallId, StoredCall>,
    /// The records a test set, which `call` answers instead of the admitted call's.
    records: BTreeMap<CallId, CallRecord>,
    admit_replies: VecDeque<AdmitReply>,
    members: BTreeMap<OpId, Vec<GroupInfo>>,
    members_replies: VecDeque<TransitionReply>,
    dispatch_replies: VecDeque<TransitionReply>,
    resolve_replies: VecDeque<TransitionReply>,
    /// The claimable expiry index: the entry of each kind about each subject, and when it is due.
    expiry: HashMap<(ExpiryKind, ExpirySubject), (ExpiryId, Ts)>,
}

pub(crate) struct FakeBackend {
    clock: Arc<ManualClock>,
    state: Mutex<FakeState>,
}

impl FakeBackend {
    pub(crate) fn new(clock: Arc<ManualClock>) -> Self {
        Self {
            clock,
            state: Mutex::new(FakeState::default()),
        }
    }

    /// Stores `revision` as the latest revision of its contract, as an accepted push does.
    pub(crate) fn store_revision(&self, revision: Revision) {
        let mut state = self.state();
        let seq = state.seq.next().expect("the fake's change sequence fits");
        state.seq = seq;
        let entry = state
            .contracts
            .entry(revision.meta.package.clone())
            .or_default();
        entry.0 = seq;
        entry.1.push(revision);
    }

    /// The next `admit` calls are answered by `replies`, in order; later calls behave normally.
    pub(crate) fn script_admits(&self, replies: impl IntoIterator<Item = AdmitReply>) {
        self.state().admit_replies.extend(replies);
    }

    /// The next `members` calls are answered by `replies`, in order; later calls behave normally. A `Stale`
    /// reply answers no group, as a membership without a live registration does.
    pub(crate) fn script_members(&self, replies: impl IntoIterator<Item = TransitionReply>) {
        self.state().members_replies.extend(replies);
    }

    /// The next `dispatch` calls are answered by `replies`, in order; later calls behave normally.
    pub(crate) fn script_dispatches(&self, replies: impl IntoIterator<Item = TransitionReply>) {
        self.state().dispatch_replies.extend(replies);
    }

    /// The next `resolve` calls are answered by `replies`, in order; later calls behave normally.
    pub(crate) fn script_resolves(&self, replies: impl IntoIterator<Item = TransitionReply>) {
        self.state().resolve_replies.extend(replies);
    }

    /// The groups `members` answers for `op`, as its live registrations advertise them.
    pub(crate) fn set_members(&self, op: &OpId, groups: Vec<GroupInfo>) {
        self.state().members.insert(op.clone(), groups);
    }

    /// The record `call` answers for the call it is about, whatever the fake admitted: what a Backend of another
    /// version, or one whose record no longer reads, returns.
    pub(crate) fn set_record(&self, call_id: CallId, record: CallRecord) {
        self.state().records.insert(call_id, record);
    }

    /// The methods received since the last call, in order.
    pub(crate) fn take_calls(&self) -> Vec<FakeCall> {
        std::mem::take(&mut self.state().calls)
    }

    /// The admitted calls with their admission time.
    pub(crate) fn admitted(&self) -> Vec<(NewCall, Ts)> {
        self.state()
            .admitted
            .values()
            .map(|stored| (stored.call.clone(), stored.admitted_at))
            .collect()
    }

    pub(crate) fn state_of(&self, call_id: &CallId) -> Option<CallState> {
        self.state()
            .admitted
            .get(call_id)
            .map(|stored| stored.state)
    }

    pub(crate) fn outcome_of(&self, call_id: &CallId) -> Option<Outcome> {
        self.state()
            .admitted
            .get(call_id)
            .and_then(|stored| stored.outcome.clone())
    }

    /// The entry of `kind` about `subject` and when it is due, while the index holds one.
    pub(crate) fn expiry_entry(
        &self,
        kind: ExpiryKind,
        subject: &ExpirySubject,
    ) -> Option<(ExpiryId, Ts)> {
        self.state().expiry.get(&(kind, subject.clone())).cloned()
    }

    fn state(&self) -> MutexGuard<'_, FakeState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn record(&self, call: FakeCall) {
        self.state().calls.push(call);
    }

    fn refused<T>(&self, method: &'static str) -> Result<T> {
        self.record(FakeCall::Refused(method));
        Err(BackendError::Internal {
            source: Box::new(FakeFailure::NotImplemented { method }),
        })
    }

    /// `admit` as the conformance suite specifies it for calls without dedup or quotas.
    fn apply_admit(&self, call: NewCall) -> Result<Admission> {
        if call.dedup.is_some() || !call.quotas.is_empty() {
            return self.refused("admit with dedup or quotas");
        }
        if let Some(detail) = invalid_new_call(&call) {
            return Err(BackendError::Invalid { detail });
        }
        let admitted_at = self.clock.now();
        let mut state = self.state();
        if let Some(stored) = state.admitted.get(&call.call_id) {
            return if stored.call == call {
                Ok(Admission::Admitted {
                    call_id: call.call_id,
                })
            } else {
                Err(BackendError::Conflict {
                    detail: format!("call id {} was admitted for another call", call.call_id),
                })
            };
        }
        let call_id = call.call_id;
        let watchdog_due = due_at(admitted_at, call.dispatch_grace);
        let deadline = call.deadline;
        state.admitted.insert(
            call_id,
            StoredCall {
                call,
                admitted_at,
                state: CallState::Admitted,
                current_attempt: AttemptNumber::FIRST,
                outcome: None,
            },
        );
        schedule(
            &mut state.expiry,
            ExpiryKind::Dispatch,
            ExpirySubject::Call(call_id),
            watchdog_due,
        );
        schedule(
            &mut state.expiry,
            ExpiryKind::CallDeadline,
            ExpirySubject::Call(call_id),
            deadline,
        );
        Ok(Admission::Admitted { call_id })
    }

    /// `members` over the membership a test set, as the port specifies it: one entry per group with live
    /// registrations.
    fn apply_members(&self, op: &OpId) -> Result<Vec<GroupInfo>> {
        let mut state = self.state();
        match state.members_replies.pop_front() {
            Some(TransitionReply::NotExecuted) => {
                return scripted(|source| BackendError::NotExecuted { source });
            }
            Some(TransitionReply::Stale) => return Ok(Vec::new()),
            None => {}
        }
        Ok(state.members.get(op).cloned().unwrap_or_default())
    }

    /// `dispatch` of a unicast call: an `ADMITTED` call becomes `QUEUED`, its `Dispatch` watchdog gives way to
    /// the `Queue` entry of the enqueued invocation.
    fn apply_dispatch(&self, call_id: CallId, spec: &DispatchSpec) -> Result<Transition> {
        let mut state = self.state();
        match state.dispatch_replies.pop_front() {
            Some(TransitionReply::NotExecuted) => {
                return scripted(|source| BackendError::NotExecuted { source });
            }
            Some(TransitionReply::Stale) => return Ok(Transition::Stale),
            None => {}
        }
        let unicast = matches!(
            &spec.target,
            Target::Group {
                branch: Branch::Unicast,
                ..
            }
        );
        if !unicast {
            drop(state);
            return self.refused("dispatch to a target other than one group of a unicast call");
        }
        let Some(stored) = state
            .admitted
            .get_mut(&call_id)
            .filter(|stored| stored.state == CallState::Admitted)
        else {
            return Ok(Transition::Stale);
        };
        stored.state = CallState::Queued;
        stored.current_attempt = spec.attempt;
        let attempt = attempt_ref(call_id, spec.attempt);
        state
            .expiry
            .remove(&(ExpiryKind::Dispatch, ExpirySubject::Call(call_id)));
        schedule(
            &mut state.expiry,
            ExpiryKind::Queue,
            ExpirySubject::Attempt(attempt),
            spec.queue_expires_at,
        );
        Ok(Transition::Applied)
    }

    /// `resolve` of the outcomes the core decides for a call no responder claimed: a pre-claim failure of the
    /// call, and the expiry of its queued invocation, which only applies while Backend time is before the
    /// deadline.
    fn apply_resolve(&self, resolve: &Resolve) -> Result<Transition> {
        let now = self.clock.now();
        let mut state = self.state();
        match state.resolve_replies.pop_front() {
            Some(TransitionReply::NotExecuted) => {
                return scripted(|source| BackendError::NotExecuted { source });
            }
            Some(TransitionReply::Stale) => return Ok(Transition::Stale),
            None => {}
        }
        if !matches!(resolve.next, Next::Final) {
            drop(state);
            return self.refused("resolve with a continuation other than Next::Final");
        }
        let (outcome, queued_attempt) = match (&resolve.reason, &resolve.target) {
            (ResolveReason::Fail { outcome }, ResolveTarget::Call(_)) => (outcome, None),
            (ResolveReason::QueueExpired { outcome }, ResolveTarget::Attempt(attempt)) => {
                (outcome, Some(attempt))
            }
            _ => {
                drop(state);
                return self.refused("resolve of something other than a unicast pre-claim outcome");
            }
        };
        let call_id = match &resolve.target {
            ResolveTarget::Call(call_id) => *call_id,
            ResolveTarget::Attempt(attempt) => attempt.call_id,
            ResolveTarget::Branch { call_id, .. } => *call_id,
        };
        let Some(stored) = state
            .admitted
            .get_mut(&call_id)
            .filter(|stored| !stored.state.is_terminal())
        else {
            return Ok(Transition::Stale);
        };
        if let Some(attempt) = queued_attempt {
            let queued = stored.state == CallState::Queued
                && attempt.attempt == stored.current_attempt
                && now < stored.call.deadline;
            if !queued {
                return Ok(Transition::Stale);
            }
        }
        stored.state = CallState::Completed;
        stored.outcome = Some(outcome.clone());
        let attempt = attempt_ref(call_id, stored.current_attempt);
        for entry in [
            (ExpiryKind::Dispatch, ExpirySubject::Call(call_id)),
            (ExpiryKind::CallDeadline, ExpirySubject::Call(call_id)),
            (ExpiryKind::Queue, ExpirySubject::Attempt(attempt)),
        ] {
            state.expiry.remove(&entry);
        }
        Ok(Transition::Applied)
    }

    /// The call as the port returns it: the record a test set, else the admitted call's, which has exactly one
    /// branch because it is unicast.
    fn stored_record(&self, call_id: &CallId) -> Option<CallRecord> {
        let state = self.state();
        if let Some(record) = state.records.get(call_id) {
            return Some(record.clone());
        }
        let stored = state.admitted.get(call_id)?;
        Some(CallRecord {
            init: stored.call.record.clone(),
            dedup: None,
            admitted_at: stored.admitted_at,
            deadline: stored.call.deadline,
            wait_until: None,
            state: stored.state,
            cancel: None,
            collect: None,
            branches: vec![BranchRecord {
                branch: Branch::Unicast,
                state: stored.state,
                current_attempt: stored.current_attempt,
                retries: 0,
                redeliveries: 0,
                pending_outcome: None,
                outcome: stored.outcome.clone(),
                attempts: Vec::new(),
            }],
            decided_outcome: None,
            progress: None,
            outcome: stored.outcome.clone(),
            expires_at: None,
        })
    }
}

fn attempt_ref(call_id: CallId, attempt: AttemptNumber) -> AttemptRef {
    AttemptRef {
        call_id,
        branch: Branch::Unicast,
        attempt,
    }
}

/// The entry of `kind` about `subject`, identified as the in-memory Backend identifies it.
fn schedule(
    expiry: &mut HashMap<(ExpiryKind, ExpirySubject), (ExpiryId, Ts)>,
    kind: ExpiryKind,
    subject: ExpirySubject,
    due_at: Ts,
) {
    let text = match &subject {
        ExpirySubject::Call(call_id) => call_id.to_string(),
        ExpirySubject::Attempt(attempt) => {
            format!("{}/{}/{}", attempt.call_id, attempt.branch, attempt.attempt)
        }
        ExpirySubject::Node(node_id) => node_id.to_string(),
        ExpirySubject::Branch { call_id, branch } => format!("{call_id}/{branch}"),
    };
    let id = ExpiryId::try_from(text).unwrap_or_else(|_empty| {
        ExpiryId::try_from("expiry").unwrap_or_else(|_empty| unreachable!())
    });
    expiry.insert((kind, subject), (id, due_at));
}

/// When something due `after` the instant expires. A duration no Backend time can hold leaves the entry at the
/// largest instant, which the fake's clock never reaches.
fn due_at(from: Ts, after: Duration) -> Ts {
    i64::try_from(after.as_micros())
        .ok()
        .and_then(|micros| from.unix_micros().checked_add(micros))
        .and_then(|micros| Ts::try_from(micros).ok())
        .unwrap_or_else(|| Ts::try_from(i64::MAX).unwrap_or(Ts::UNIX_EPOCH))
}

/// The checks of F115 that a call without dedup or quotas can fail.
fn invalid_new_call(call: &NewCall) -> Option<String> {
    let record = &call.record;
    let policy = record.policy.as_ref();
    let problem = if record.call_id != call.call_id.to_string() {
        "the record names another call"
    } else if record.op_id != call.op.to_string() {
        "the record names another op"
    } else if record.revision == 0 {
        "the record has revision 0"
    } else if record.exchange_pattern == 0 {
        "the record has no exchange pattern"
    } else if policy.is_none() {
        "the record has no policy snapshot"
    } else if policy.is_some_and(|policy| policy.dispatch == 0) {
        "the policy snapshot has no dispatch"
    } else if policy.is_some_and(|policy| policy.attempt_timeout_ms == Some(0)) {
        "the policy snapshot has a zero attempt timeout"
    } else if policy.is_some_and(|policy| policy.progress_interval_ms == Some(0)) {
        "the policy snapshot has a zero progress interval"
    } else if call.dispatch_grace.is_zero()
        || !call.dispatch_grace.subsec_nanos().is_multiple_of(1_000)
    {
        "the dispatch grace is not a positive number of microseconds"
    } else {
        return None;
    };
    Some(problem.to_owned())
}

fn scripted<T>(kind: fn(Box<FakeFailure>) -> BackendError) -> Result<T> {
    Err(kind(Box::new(FakeFailure::Scripted)))
}

#[async_trait::async_trait]
impl Backend for FakeBackend {
    fn capabilities(&self) -> &Capabilities {
        &CAPABILITIES
    }

    async fn now(&self) -> Result<Ts> {
        self.record(FakeCall::Now);
        Ok(self.clock.now())
    }

    async fn layout_version(&self) -> Result<Option<u32>> {
        self.refused("layout_version")
    }

    async fn migrate(&self, _to: u32) -> Result<()> {
        self.refused("migrate")
    }

    async fn put_revision(&self, _w: RevisionWrite, _expect_seq: Seq) -> Result<PutRevision> {
        self.refused("put_revision")
    }

    async fn delete_contract(
        &self,
        _package: &ContractPackage,
        _expect_seq: Seq,
    ) -> Result<PutRevision> {
        self.refused("delete_contract")
    }

    async fn contracts(&self, since: Seq) -> Result<ContractChanges> {
        self.record(FakeCall::Contracts { since });
        let state = self.state();
        let changes = state
            .contracts
            .values()
            .filter(|(changed_at, _)| *changed_at > since)
            .filter_map(|(_, revisions)| revisions.last().cloned())
            .map(ContractChange::Latest)
            .collect();
        Ok(ContractChanges {
            seq: state.seq,
            changes,
        })
    }

    async fn revision(
        &self,
        package: &ContractPackage,
        rev: RevisionNumber,
    ) -> Result<Option<Revision>> {
        self.record(FakeCall::Revision {
            package: package.clone(),
            rev,
        });
        Ok(self
            .state()
            .contracts
            .get(package)
            .and_then(|(_, revisions)| {
                revisions
                    .iter()
                    .find(|revision| revision.meta.revision == rev)
                    .cloned()
            }))
    }

    async fn revisions(&self, _package: &ContractPackage) -> Result<Vec<RevisionMeta>> {
        self.refused("revisions")
    }

    async fn node_heartbeat(&self, _node: &NodeInfo, _ttl: Duration) -> Result<()> {
        self.refused("node_heartbeat")
    }

    async fn node_leave(&self, _node_id: &NodeId) -> Result<()> {
        self.refused("node_leave")
    }

    async fn nodes(&self) -> Result<Vec<NodeInfo>> {
        self.refused("nodes")
    }

    async fn register(&self, _r: Registration) -> Result<RegId> {
        self.refused("register")
    }

    async fn renew(&self, _session: &SessionId, _regs: &[RegRenewal]) -> Result<Vec<LeaseState>> {
        self.refused("renew")
    }

    async fn deregister(&self, _reg_id: &RegId) -> Result<()> {
        self.refused("deregister")
    }

    async fn members(&self, op: &OpId) -> Result<Vec<GroupInfo>> {
        self.record(FakeCall::Members { op: op.clone() });
        self.apply_members(op)
    }

    async fn registrations(&self, _f: RegFilter, _page: Page) -> Result<Paged<RegistrationInfo>> {
        self.refused("registrations")
    }

    async fn admit(&self, c: NewCall) -> Result<Admission> {
        self.record(FakeCall::Admit(c.clone()));
        let reply = self.state().admit_replies.pop_front();
        match reply {
            None => self.apply_admit(c),
            Some(AdmitReply::NotExecuted) => {
                scripted(|source| BackendError::NotExecuted { source })
            }
            Some(AdmitReply::Ambiguous { executed }) => {
                if executed {
                    self.apply_admit(c)?;
                }
                scripted(|source| BackendError::Ambiguous { source })
            }
            Some(AdmitReply::NoAnswer) => future::pending().await,
            Some(AdmitReply::Answer(admission)) => Ok(admission),
        }
    }

    async fn wait(
        &self,
        _call: &CallId,
        _until: Ts,
        _recheck_at: Option<Ts>,
    ) -> Result<Transition> {
        self.refused("wait")
    }

    async fn dispatch(&self, call: &CallId, d: DispatchSpec) -> Result<Transition> {
        self.record(FakeCall::Dispatch {
            call_id: *call,
            spec: d.clone(),
        });
        self.apply_dispatch(*call, &d)
    }

    async fn claim_invocations(&self, _c: ClaimRequest) -> Result<Vec<Invocation>> {
        self.refused("claim_invocations")
    }

    async fn complete(
        &self,
        _a: &AttemptRef,
        _r: AttemptResult,
        _next: Next,
    ) -> Result<Completion> {
        self.refused("complete")
    }

    async fn resolve(&self, r: Resolve) -> Result<Transition> {
        self.record(FakeCall::Resolve(r.clone()));
        self.apply_resolve(&r)
    }

    async fn progress(&self, _p: &[AttemptProgress]) -> Result<Vec<AttemptState>> {
        self.refused("progress")
    }

    async fn cancel(&self, _s: CallSelector, _c: CancelRequest) -> Result<CancelResult> {
        self.refused("cancel")
    }

    async fn call(&self, id: &CallId) -> Result<Option<CallRecord>> {
        self.record(FakeCall::Call { call_id: *id });
        Ok(self.stored_record(id))
    }

    async fn calls(&self, _f: CallFilter, _page: Page) -> Result<Paged<CallSummary>> {
        self.refused("calls")
    }

    async fn result(&self, _id: &CallId) -> Result<Option<StoredResult>> {
        self.refused("result")
    }

    async fn dedup_record(
        &self,
        _op: &OpId,
        _scope: &str,
        _key: &str,
    ) -> Result<Option<DedupRecord>> {
        self.refused("dedup_record")
    }

    async fn grant(&self, _s: &StreamRef, _granted_seq: u64, _granted_bytes: u64) -> Result<()> {
        self.refused("grant")
    }

    async fn stream_state(&self, _s: &StreamRef) -> Result<StreamState> {
        self.refused("stream_state")
    }

    async fn append(&self, _s: &StreamRef, _item: StreamItem) -> Result<AppendResult> {
        self.refused("append")
    }

    async fn read(&self, _s: &StreamRef, _from_seq: u64, _max: u32) -> Result<Vec<StreamItem>> {
        self.refused("read")
    }

    async fn claim_expired(
        &self,
        _kind: ExpiryKind,
        _batch: u32,
        _claim_ttl: Duration,
    ) -> Result<Vec<Expired>> {
        self.refused("claim_expired")
    }

    async fn ack_expired(&self, kind: ExpiryKind, ids: &[ExpiryId]) -> Result<()> {
        self.record(FakeCall::AckExpired {
            kind,
            ids: ids.to_vec(),
        });
        let mut state = self.state();
        state
            .expiry
            .retain(|(entry_kind, _), (id, _)| *entry_kind != kind || !ids.contains(id));
        Ok(())
    }

    async fn sweep(&self, _kind: SweepKind, _batch: u32) -> Result<u64> {
        self.refused("sweep")
    }

    async fn subscribe(&self, _channels: &[Channel]) -> Result<EventStream> {
        self.refused("subscribe")
    }

    async fn unsubscribe(&self, _channels: &[Channel]) -> Result<()> {
        self.refused("unsubscribe")
    }

    async fn notify(&self, _channel: Channel, _event: Event) -> Result<()> {
        self.refused("notify")
    }

    async fn put_dek(&self, _dek: WrappedDek) -> Result<()> {
        self.refused("put_dek")
    }

    async fn dek(&self, _id: &DekId) -> Result<Option<WrappedDek>> {
        self.refused("dek")
    }

    async fn append_audit(&self, _e: AuditEvent) -> Result<()> {
        self.refused("append_audit")
    }

    async fn audit(&self, _f: AuditFilter, _page: Page) -> Result<Paged<AuditEvent>> {
        self.refused("audit")
    }
}
