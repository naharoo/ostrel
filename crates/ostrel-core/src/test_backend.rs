//! A Backend fake for the core's unit tests, by maintainer decision: the core may not depend on a Backend adapter,
//! even as a dev-dependency.
//!
//! It implements only what admission needs, as the port documents it: `now` from its own `ManualClock`, the
//! contract reads (`contracts`, `revision`) over revisions the test stores, and `admit` with the replay and
//! conflict rules of the conformance suite (F17, F72, F115). Scripted replies make the next `admit` calls fail
//! the way networks do. It records every method called, in order. Every other method fails loudly.
//!
//! It can drift from the real Backends; the conformance suite is what keeps those honest.

use std::collections::{BTreeMap, VecDeque};
use std::future;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use ostrel_backend::types::{
    Admission, AppendResult, AttemptProgress, AttemptResult, AttemptState, AuditEvent, AuditFilter,
    CallFilter, CallRecord, CallSelector, CallSummary, CancelRequest, CancelResult, Capabilities,
    Channel, ClaimRequest, Completion, ContractChange, ContractChanges, DedupRecord, DispatchSpec,
    Event, EventStream, Expired, ExpiryId, ExpiryKind, GroupInfo, Invocation, LeaseState, NewCall,
    Next, NodeInfo, Page, Paged, PutRevision, RegFilter, RegRenewal, Registration,
    RegistrationInfo, Resolve, Revision, RevisionMeta, RevisionNumber, RevisionWrite, Seq,
    SessionId, StoredResult, StreamItem, StreamRef, StreamState, SweepKind, Transition, WrappedDek,
};
use ostrel_backend::{Backend, BackendError, Clock, ManualClock, Result};

#[cfg(test)]
#[path = "test_backend_test.rs"]
mod test_backend_test;
use ostrel_proto::identifiers::{
    AttemptRef, CallId, ContractPackage, DekId, NodeId, OpId, RegId, Ts,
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

#[derive(Debug, thiserror::Error)]
pub(crate) enum FakeFailure {
    #[error("the fake Backend does not implement {method}")]
    NotImplemented { method: &'static str },
    #[error("scripted network failure")]
    Scripted,
}

#[derive(Default)]
struct FakeState {
    calls: Vec<FakeCall>,
    seq: Seq,
    /// Every stored revision of each contract, oldest first, with the change sequence of its contract.
    contracts: BTreeMap<ContractPackage, (Seq, Vec<Revision>)>,
    admitted: BTreeMap<CallId, (NewCall, Ts)>,
    admit_replies: VecDeque<AdmitReply>,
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

    /// The methods received since the last call, in order.
    pub(crate) fn take_calls(&self) -> Vec<FakeCall> {
        std::mem::take(&mut self.state().calls)
    }

    /// The admitted calls with their admission time.
    pub(crate) fn admitted(&self) -> Vec<(NewCall, Ts)> {
        self.state().admitted.values().cloned().collect()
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
        let mut state = self.state();
        if let Some((admitted, _)) = state.admitted.get(&call.call_id) {
            return if *admitted == call {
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
        state.admitted.insert(call_id, (call, self.clock.now()));
        Ok(Admission::Admitted { call_id })
    }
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

    async fn members(&self, _op: &OpId) -> Result<Vec<GroupInfo>> {
        self.refused("members")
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

    async fn dispatch(&self, _call: &CallId, _d: DispatchSpec) -> Result<Transition> {
        self.refused("dispatch")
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

    async fn resolve(&self, _r: Resolve) -> Result<Transition> {
        self.refused("resolve")
    }

    async fn progress(&self, _p: &[AttemptProgress]) -> Result<Vec<AttemptState>> {
        self.refused("progress")
    }

    async fn cancel(&self, _s: CallSelector, _c: CancelRequest) -> Result<CancelResult> {
        self.refused("cancel")
    }

    async fn call(&self, _id: &CallId) -> Result<Option<CallRecord>> {
        self.refused("call")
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

    async fn ack_expired(&self, _kind: ExpiryKind, _ids: &[ExpiryId]) -> Result<()> {
        self.refused("ack_expired")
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
