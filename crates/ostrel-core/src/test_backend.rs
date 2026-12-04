//! A Backend fake for the core's unit tests, by maintainer decision: the core may not depend on a Backend adapter,
//! even as a dev-dependency.
//!
//! It implements only what admission, dispatch and the responder sessions need, as the port documents it: `now`
//! from its own `ManualClock`, the contract reads (`contracts`, `revision`) over revisions the test stores,
//! `admit` with the replay and conflict rules of the conformance suite (F17, F72, F115), the membership a test
//! sets or the live registrations make, the registration transitions (`register`, `renew`, `deregister`), and the
//! transitions of a unicast call without retries — `dispatch`, `claim_invocations`, `complete`, `progress`,
//! `resolve` of a pre-claim outcome and of a queue expiry, `call` and `ack_expired`. It keeps the `Dispatch`,
//! `CallDeadline`, `Queue` and `AttemptLease` expiry entries of a call, each removed by the transition that ends
//! what it is about. Scripted replies make the next calls fail the way networks do or answer `Stale`. It records
//! every method called, in order. Every other method fails loudly.
//!
//! It can drift from the real Backends; the conformance suite is what keeps those honest.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::future;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use bytes::Bytes;
use ostrel_backend::types::{
    Admission, AppendResult, AttemptProgress, AttemptRecord, AttemptResult, AttemptState,
    AuditEvent, AuditFilter, BranchRecord, CallFilter, CallRecord, CallSelector, CallState,
    CallSummary, CancelRequest, CancelResult, Capabilities, Channel, ClaimId, ClaimRequest,
    Completion, ContractChange, ContractChanges, DedupRecord, DispatchSpec, Event, EventStream,
    Expired, ExpiryId, ExpiryKind, ExpirySubject, GroupInfo, Invocation, LeaseState, NewCall, Next,
    NodeInfo, Page, Paged, PutRevision, RegFilter, RegRenewal, Registration, RegistrationInfo,
    Resolve, ResolveReason, ResolveTarget, Revision, RevisionMeta, RevisionNumber, RevisionWrite,
    Seq, SessionId, StoppingMark, StoredResult, StreamItem, StreamRef, StreamState, SweepKind,
    Target, Transition, WrappedDek, expires_at,
};
use ostrel_backend::{Backend, BackendError, Clock, ManualClock, Result};
use ostrel_proto::ostrel::gateway::v1::{ExchangePattern, Executed, Outcome, OutcomeCode};

#[cfg(test)]
#[path = "test_backend_test.rs"]
mod test_backend_test;
use ostrel_proto::identifiers::{
    AttemptNumber, AttemptRef, Branch, CallId, ContractPackage, DekId, GroupName, NodeId, OpId,
    RegId, Ts,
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
    Register(Registration),
    Renew {
        session: SessionId,
        regs: Vec<RegRenewal>,
    },
    Deregister {
        reg_id: RegId,
    },
    Dispatch {
        call_id: CallId,
        spec: DispatchSpec,
    },
    ClaimInvocations(ClaimRequest),
    Complete {
        attempt: AttemptRef,
        result: AttemptResult,
        next: Next,
    },
    Progress(Vec<AttemptProgress>),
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

/// A method a test makes fail as never sent, for the methods whose failure the node must handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum FailingMethod {
    Members,
    Register,
    Renew,
    ClaimInvocations,
    Progress,
    Call,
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

/// How the fake answers one `complete`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CompleteReply {
    /// Fails as never sent, which a node may repeat.
    NotExecuted,
    /// Fails in a way no repetition fixes.
    Internal,
    /// Answers with this completion instead of recording the result.
    Answer(Completion),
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
    /// The group its invocation waits in while the call is `QUEUED`, and when the invocation leaves the queue.
    queued_in: Option<(GroupName, Ts)>,
    /// The attempt a responder claimed; a call of the core loop has at most one.
    attempt: Option<StoredAttempt>,
}

#[derive(Debug, Clone, PartialEq)]
struct StoredAttempt {
    record: AttemptRecord,
    /// The result accepted from the attempt and the answer given, so an exact replay repeats it.
    accepted: Option<(AttemptResult, Completion)>,
}

/// A registration the fake holds, with its lease and the credits it last advertised.
#[derive(Debug, Clone, PartialEq, Eq)]
struct StoredRegistration {
    registration: Registration,
    advertised_credits: u32,
    expires_at: Ts,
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
    registrations: BTreeMap<RegId, StoredRegistration>,
    /// The invocations each claim handed out, so a replay by claim id returns them again.
    claim_replays: BTreeMap<ClaimId, Vec<Invocation>>,
    admit_replies: VecDeque<AdmitReply>,
    /// The membership a test set for an op, which `members` answers instead of the derived one.
    members: BTreeMap<OpId, Vec<GroupInfo>>,
    /// How many of the next calls of each method fail as never sent.
    failures: BTreeMap<FailingMethod, u32>,
    dispatch_replies: VecDeque<TransitionReply>,
    resolve_replies: VecDeque<TransitionReply>,
    complete_replies: VecDeque<CompleteReply>,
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

    /// The next `calls` calls of `method` fail as never sent; later calls answer normally.
    pub(crate) fn fail(&self, method: FailingMethod, calls: u32) {
        self.state().failures.insert(method, calls);
    }

    /// The next `dispatch` calls are answered by `replies`, in order; later calls behave normally.
    pub(crate) fn script_dispatches(&self, replies: impl IntoIterator<Item = TransitionReply>) {
        self.state().dispatch_replies.extend(replies);
    }

    /// The next `resolve` calls are answered by `replies`, in order; later calls behave normally.
    pub(crate) fn script_resolves(&self, replies: impl IntoIterator<Item = TransitionReply>) {
        self.state().resolve_replies.extend(replies);
    }

    /// The next `complete` calls are answered by `replies`, in order; later calls behave normally.
    pub(crate) fn script_completes(&self, replies: impl IntoIterator<Item = CompleteReply>) {
        self.state().complete_replies.extend(replies);
    }

    /// The groups `members` answers for `op`, instead of the ones its live registrations make.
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

    /// The registration the fake holds under `reg_id`, whether its lease is still live or not, with the credits
    /// it last advertised and when its lease ends.
    pub(crate) fn registration(&self, reg_id: &RegId) -> Option<(Registration, u32, Ts)> {
        self.state().registrations.get(reg_id).map(|stored| {
            (
                stored.registration.clone(),
                stored.advertised_credits,
                stored.expires_at,
            )
        })
    }

    /// The record of the attempt a responder claimed of the call, with its outcome once it ended.
    pub(crate) fn attempt_of(&self, call_id: &CallId) -> Option<AttemptRecord> {
        self.state()
            .admitted
            .get(call_id)
            .and_then(|stored| stored.attempt.as_ref())
            .map(|attempt| attempt.record.clone())
    }

    /// Marks the claimed attempt of the call stopping for `reason`, as a cancel or a deadline does.
    pub(crate) fn stop_attempt(&self, call_id: &CallId, reason: &str) {
        let since = self.clock.now();
        let attempt = self
            .state()
            .admitted
            .get_mut(call_id)
            .and_then(|stored| stored.attempt.as_mut())
            .expect("the call has a claimed attempt")
            .record
            .stopping
            .replace(StoppingMark {
                reason: reason.to_owned(),
                since,
            });
        drop(attempt);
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
                queued_in: None,
                attempt: None,
            },
        );
        schedule_call_entry(
            &mut state.expiry,
            ExpiryKind::Dispatch,
            call_id,
            watchdog_due,
        );
        schedule_call_entry(
            &mut state.expiry,
            ExpiryKind::CallDeadline,
            call_id,
            deadline,
        );
        Ok(Admission::Admitted { call_id })
    }

    /// `members` as the port specifies it: one entry per group with live registrations serving the op, or the
    /// membership a test set for it.
    fn apply_members(&self, op: &OpId) -> Result<Vec<GroupInfo>> {
        let now = self.clock.now();
        let mut state = self.state();
        if failing(&mut state, FailingMethod::Members) {
            return scripted(|source| BackendError::NotExecuted { source });
        }
        if let Some(groups) = state.members.get(op) {
            return Ok(groups.clone());
        }
        Ok(derived_members(&state, op, now))
    }

    /// `register` as the port specifies it: idempotent by reg id, and a re-registration re-binds the live
    /// registration to its new Session and node, takes the new capacity, labels and lease ttl and keeps the
    /// credits it advertised. Its group and ops cannot change.
    fn apply_register(&self, registration: Registration) -> Result<RegId> {
        let now = self.clock.now();
        let mut state = self.state();
        if failing(&mut state, FailingMethod::Register) {
            return scripted(|source| BackendError::NotExecuted { source });
        }
        if let Some(detail) = invalid_registration(&registration) {
            return Err(BackendError::Invalid { detail });
        }
        let expires_at =
            expires_at(now, registration.lease_ttl).map_err(|error| BackendError::Invalid {
                detail: error.to_string(),
            })?;
        let live = state
            .registrations
            .get(&registration.reg_id)
            .filter(|stored| stored.expires_at > now);
        let advertised_credits = match live {
            Some(stored)
                if stored.registration.group != registration.group
                    || stored.registration.ops != registration.ops =>
            {
                return Err(BackendError::Conflict {
                    detail: format!(
                        "registration {} is live with another group or other ops",
                        registration.reg_id
                    ),
                });
            }
            Some(stored) => stored.advertised_credits,
            None => registration.capacity,
        };
        let reg_id = registration.reg_id;
        state.registrations.insert(
            reg_id,
            StoredRegistration {
                registration,
                advertised_credits,
                expires_at,
            },
        );
        Ok(reg_id)
    }

    /// `renew` as the port specifies it: one lease state per renewal, in order, and only the Session a live
    /// registration is bound to renews it.
    fn apply_renew(&self, session: &SessionId, regs: &[RegRenewal]) -> Result<Vec<LeaseState>> {
        let now = self.clock.now();
        let mut state = self.state();
        if failing(&mut state, FailingMethod::Renew) {
            return scripted(|source| BackendError::NotExecuted { source });
        }
        let mut leases = Vec::with_capacity(regs.len());
        for renewal in regs {
            let held = state
                .registrations
                .get_mut(&renewal.reg_id)
                .filter(|stored| {
                    stored.expires_at > now && stored.registration.session_id == *session
                });
            let lease =
                match held {
                    Some(stored) => {
                        stored.expires_at = expires_at(now, stored.registration.lease_ttl)
                            .map_err(|error| BackendError::Invalid {
                                detail: error.to_string(),
                            })?;
                        stored.advertised_credits = renewal.advertised_credits;
                        LeaseState::Ok {
                            expires_at: stored.expires_at,
                        }
                    }
                    None => LeaseState::Gone,
                };
            leases.push(lease);
        }
        Ok(leases)
    }

    /// `claim_invocations` as the port specifies it: a replay by claim id returns the same invocations, and
    /// otherwise the registration's Session claims up to `max` queued invocations of its ops in its group whose
    /// queue expiry has not passed, starting an attempt for each.
    fn apply_claim(&self, request: &ClaimRequest) -> Result<Vec<Invocation>> {
        let now = self.clock.now();
        let lease_expires_at =
            expires_at(now, request.lease_ttl).map_err(|error| BackendError::Invalid {
                detail: error.to_string(),
            })?;
        let mut state = self.state();
        if failing(&mut state, FailingMethod::ClaimInvocations) {
            return scripted(|source| BackendError::NotExecuted { source });
        }
        if request.max == 0 {
            return Err(BackendError::Invalid {
                detail: "a claim needs a max of at least one invocation".to_owned(),
            });
        }
        if let Some(replayed) = state.claim_replays.get(&request.claim_id) {
            return Ok(replayed.clone());
        }
        let held = state
            .registrations
            .get(&request.reg_id)
            .filter(|stored| {
                stored.expires_at > now && stored.registration.session_id == request.session_id
            })
            .map(|stored| stored.registration.clone());
        let invocations = match held {
            Some(registration) => {
                let claimable = claimable_calls(&state, &registration, now, request.max);
                claimable
                    .into_iter()
                    .filter_map(|call_id| {
                        start_attempt(
                            &mut state,
                            call_id,
                            &registration,
                            request,
                            now,
                            lease_expires_at,
                        )
                    })
                    .collect()
            }
            None => Vec::new(),
        };
        state
            .claim_replays
            .insert(request.claim_id.clone(), invocations.clone());
        Ok(invocations)
    }

    /// `complete` as the port specifies it for a call with one attempt: an exact replay repeats its answer, a
    /// result after a final one is already completed, and any other result ends its attempt and completes the
    /// call with the outcome the result makes of it.
    fn apply_complete(
        &self,
        attempt_ref: &AttemptRef,
        result: AttemptResult,
        next: &Next,
    ) -> Result<Completion> {
        let now = self.clock.now();
        let mut state = self.state();
        match state.complete_replies.pop_front() {
            Some(CompleteReply::NotExecuted) => {
                return scripted(|source| BackendError::NotExecuted { source });
            }
            Some(CompleteReply::Internal) => {
                return scripted(|source| BackendError::Internal { source });
            }
            Some(CompleteReply::Answer(completion)) => return Ok(completion),
            None => {}
        }
        if !matches!(next, Next::Final) {
            drop(state);
            return self.refused("complete with a continuation other than Next::Final");
        }
        if let AttemptResult::AppError { err, retryable } = &result {
            err.app_error(*retryable)
                .map_err(|error| BackendError::Invalid {
                    detail: error.to_string(),
                })?;
        }
        if attempt_ref.branch != Branch::Unicast {
            return Ok(Completion::Gone);
        }
        let Some(stored) = state.admitted.get_mut(&attempt_ref.call_id) else {
            return Ok(Completion::Gone);
        };
        let Some(attempt) = stored
            .attempt
            .as_mut()
            .filter(|attempt| attempt.record.attempt == attempt_ref.attempt)
        else {
            return Ok(Completion::Gone);
        };
        if let Some((accepted, completion)) = &attempt.accepted {
            return Ok(if *accepted == result {
                *completion
            } else {
                Completion::AlreadyCompleted
            });
        }
        let outcome = outcome_of_result(&result, attempt.record.stopping.is_some());
        let completion = Completion::Accepted { is_final: true };
        attempt.accepted = Some((result, completion));
        attempt.record.outcome = Some(outcome.clone());
        attempt.record.ended_at = Some(now);
        stored.state = CallState::Completed;
        stored.outcome = Some(outcome);
        stored.queued_in = None;
        let call_id = attempt_ref.call_id;
        forget_call_entries(&mut state, call_id, attempt_ref.clone());
        Ok(completion)
    }

    /// `progress` as the port specifies it for heartbeats without a progress report: one state per entry, in
    /// order, re-homing each live attempt to the reporting Session and node and renewing its lease.
    fn apply_progress(&self, entries: &[AttemptProgress]) -> Result<Vec<AttemptState>> {
        let now = self.clock.now();
        if entries.iter().any(|entry| entry.progress.is_some()) {
            return self.refused("progress carrying a progress report");
        }
        let mut state = self.state();
        if failing(&mut state, FailingMethod::Progress) {
            return scripted(|source| BackendError::NotExecuted { source });
        }
        let lease_ends = entries
            .iter()
            .map(|entry| expires_at(now, entry.lease_ttl))
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|error| BackendError::Invalid {
                detail: error.to_string(),
            })?;
        Ok(entries
            .iter()
            .zip(lease_ends)
            .map(|(entry, lease_expires_at)| {
                renew_attempt(&mut state, entry, lease_expires_at, now)
            })
            .collect())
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
        let Target::Group {
            branch: Branch::Unicast,
            group,
        } = &spec.target
        else {
            drop(state);
            return self.refused("dispatch to a target other than one group of a unicast call");
        };
        let group = group.clone();
        let Some(stored) = state
            .admitted
            .get_mut(&call_id)
            .filter(|stored| stored.state == CallState::Admitted)
        else {
            return Ok(Transition::Stale);
        };
        stored.state = CallState::Queued;
        stored.current_attempt = spec.attempt;
        stored.queued_in = Some((group, spec.queue_expires_at));
        let attempt = attempt_ref(call_id, spec.attempt);
        state
            .expiry
            .remove(&(ExpiryKind::Dispatch, ExpirySubject::Call(call_id)));
        schedule_attempt_entry(
            &mut state.expiry,
            ExpiryKind::Queue,
            attempt,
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
            ResolveTarget::Attempt(attempt) => attempt.call_id,
            ResolveTarget::Call(call_id) | ResolveTarget::Branch { call_id, .. } => *call_id,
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
        stored.queued_in = None;
        let attempt = attempt_ref(call_id, stored.current_attempt);
        forget_call_entries(&mut state, call_id, attempt);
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
                attempts: stored
                    .attempt
                    .iter()
                    .map(|attempt| attempt.record.clone())
                    .collect(),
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

/// Whether this call of `method` is one a test made fail, counting it off.
fn failing(state: &mut FakeState, method: FailingMethod) -> bool {
    let Some(left) = state
        .failures
        .get(&method)
        .and_then(|calls| calls.checked_sub(1))
    else {
        return false;
    };
    state.failures.insert(method, left);
    true
}

/// One entry per group with live registrations serving `op`, by group name, as `members` returns it.
fn derived_members(state: &FakeState, op: &OpId, now: Ts) -> Vec<GroupInfo> {
    let mut groups: BTreeMap<&GroupName, GroupInfo> = BTreeMap::new();
    for stored in state
        .registrations
        .values()
        .filter(|stored| stored.expires_at > now && stored.registration.ops.contains(op))
    {
        let group = &stored.registration.group;
        let info = groups.entry(group).or_insert_with(|| GroupInfo {
            group: group.clone(),
            live_registrations: 0,
            advertised_credits: 0,
        });
        info.live_registrations += 1;
        info.advertised_credits += u64::from(stored.advertised_credits);
    }
    groups.into_values().collect()
}

/// Why a registration is not one a Backend stores.
fn invalid_registration(registration: &Registration) -> Option<String> {
    if registration.ops.is_empty() {
        return Some(format!("registration {} serves no op", registration.reg_id));
    }
    let mut seen = BTreeSet::new();
    registration
        .ops
        .iter()
        .find(|op| !seen.insert(*op))
        .map(|op| {
            format!(
                "registration {} lists op {op} more than once",
                registration.reg_id
            )
        })
}

/// The calls whose queued invocation the registration may claim, oldest call id first, at most `max`.
fn claimable_calls(
    state: &FakeState,
    registration: &Registration,
    now: Ts,
    max: u32,
) -> Vec<CallId> {
    let limit = usize::try_from(max).unwrap_or(usize::MAX);
    state
        .admitted
        .iter()
        .filter(|(_, stored)| stored.state == CallState::Queued)
        .filter(|(_, stored)| registration.ops.contains(&stored.call.op))
        .filter(|(_, stored)| {
            stored
                .queued_in
                .as_ref()
                .is_some_and(|(group, expires_at)| {
                    *group == registration.group && *expires_at > now
                })
        })
        .map(|(call_id, _)| *call_id)
        .take(limit)
        .collect()
}

/// Starts the attempt of the call's queued invocation: the call becomes `RUNNING`, its `Queue` entry gives way
/// to the attempt's `AttemptLease` entry, and the invocation goes to the responder.
fn start_attempt(
    state: &mut FakeState,
    call_id: CallId,
    registration: &Registration,
    request: &ClaimRequest,
    claimed_at: Ts,
    lease_expires_at: Ts,
) -> Option<Invocation> {
    let stored = state.admitted.get_mut(&call_id)?;
    let (group, _) = stored.queued_in.take()?;
    let attempt = attempt_ref(call_id, stored.current_attempt);
    let record = &stored.call.record;
    let invocation = Invocation {
        attempt_ref: attempt.clone(),
        op: stored.call.op.clone(),
        revision: RevisionNumber::try_from(record.revision)
            .expect("an admitted call's record never names revision 0"),
        exchange_pattern: ExchangePattern::try_from(record.exchange_pattern)
            .expect("an admitted call's record always names an exchange pattern"),
        deadline: stored.call.deadline,
        idempotency_key: Some(record.idempotency_key.clone()).filter(|key| !key.is_empty()),
        payload: Bytes::from(record.request.clone()),
        metadata: Bytes::from(record.metadata.clone()),
        forward: Bytes::from(record.forward.clone()),
        trace: record.trace.clone().unwrap_or_default(),
        lease_expires_at,
    };
    stored.state = CallState::Running;
    stored.attempt = Some(StoredAttempt {
        record: AttemptRecord {
            attempt: attempt.attempt,
            group,
            reg_id: registration.reg_id,
            session_id: request.session_id.clone(),
            node_id: request.node_id,
            labels: registration.labels.clone(),
            claimed_at,
            lease_expires_at,
            stopping: None,
            outcome: None,
            ended_at: None,
        },
        accepted: None,
    });
    state
        .expiry
        .remove(&(ExpiryKind::Queue, ExpirySubject::Attempt(attempt.clone())));
    schedule_attempt_entry(
        &mut state.expiry,
        ExpiryKind::AttemptLease,
        attempt,
        lease_expires_at,
    );
    Some(invocation)
}

/// Renews one heartbeat entry's attempt lease, re-homing the attempt to the reporting Session and node.
fn renew_attempt(
    state: &mut FakeState,
    entry: &AttemptProgress,
    lease_expires_at: Ts,
    now: Ts,
) -> AttemptState {
    let attempt_ref = &entry.attempt_ref;
    if attempt_ref.branch != Branch::Unicast {
        return AttemptState::Gone;
    }
    let live = state
        .admitted
        .get_mut(&attempt_ref.call_id)
        .and_then(|stored| stored.attempt.as_mut())
        .filter(|attempt| attempt.record.attempt == attempt_ref.attempt)
        .filter(|attempt| attempt.record.ended_at.is_none())
        .filter(|attempt| attempt.record.lease_expires_at > now);
    let Some(attempt) = live else {
        return AttemptState::Gone;
    };
    attempt.record.session_id = entry.session_id.clone();
    attempt.record.node_id = entry.node_id;
    attempt.record.lease_expires_at = lease_expires_at;
    let state_of_attempt = match &attempt.record.stopping {
        Some(stopping) => AttemptState::CancelRequested {
            reason: stopping.reason.clone(),
        },
        None => AttemptState::Running,
    };
    schedule_attempt_entry(
        &mut state.expiry,
        ExpiryKind::AttemptLease,
        attempt_ref.clone(),
        lease_expires_at,
    );
    state_of_attempt
}

/// What a responder's result makes of its attempt, with the `executed` the outcome catalogue gives it.
fn outcome_of_result(result: &AttemptResult, stopping: bool) -> Outcome {
    let of_attempt = |code: OutcomeCode, executed: Executed| Outcome {
        code: code.into(),
        executed: executed.into(),
        ..Outcome::default()
    };
    match result {
        AttemptResult::Ok { .. } => of_attempt(OutcomeCode::Ok, Executed::Yes),
        AttemptResult::AppError { err, retryable } => {
            let executed = if *retryable {
                Executed::No
            } else {
                Executed::Yes
            };
            Outcome {
                app_error: err.app_error(*retryable).ok(),
                ..of_attempt(OutcomeCode::AppError, executed)
            }
        }
        AttemptResult::Failed {
            detail,
            detail_code,
        } => Outcome {
            detail: detail.clone(),
            detail_code: detail_code.clone(),
            ..of_attempt(OutcomeCode::ResponderFailed, Executed::Unknown)
        },
        AttemptResult::Cancelled if stopping => {
            of_attempt(OutcomeCode::Cancelled, Executed::Unknown)
        }
        AttemptResult::Cancelled => Outcome {
            detail_code: "UNREQUESTED_CANCEL".to_owned(),
            ..of_attempt(OutcomeCode::ResponderFailed, Executed::Unknown)
        },
    }
}

/// Drops every expiry entry of a call that has become terminal.
fn forget_call_entries(state: &mut FakeState, call_id: CallId, attempt: AttemptRef) {
    for entry in [
        (ExpiryKind::Dispatch, ExpirySubject::Call(call_id)),
        (ExpiryKind::CallDeadline, ExpirySubject::Call(call_id)),
        (ExpiryKind::Queue, ExpirySubject::Attempt(attempt.clone())),
        (ExpiryKind::AttemptLease, ExpirySubject::Attempt(attempt)),
    ] {
        state.expiry.remove(&entry);
    }
}

/// The entry of `kind` about a call, identified as the in-memory Backend identifies it.
fn schedule_call_entry(
    expiry: &mut HashMap<(ExpiryKind, ExpirySubject), (ExpiryId, Ts)>,
    kind: ExpiryKind,
    call_id: CallId,
    due_at: Ts,
) {
    let id = ExpiryId::try_from(call_id.to_string()).expect("a call id is never empty");
    expiry.insert((kind, ExpirySubject::Call(call_id)), (id, due_at));
}

/// The entry of `kind` about an attempt, identified as the in-memory Backend identifies it.
fn schedule_attempt_entry(
    expiry: &mut HashMap<(ExpiryKind, ExpirySubject), (ExpiryId, Ts)>,
    kind: ExpiryKind,
    attempt: AttemptRef,
    due_at: Ts,
) {
    let id = ExpiryId::try_from(format!(
        "{}/{}/{}",
        attempt.call_id, attempt.branch, attempt.attempt
    ))
    .expect("an attempt entry id starts with a call id");
    expiry.insert((kind, ExpirySubject::Attempt(attempt)), (id, due_at));
}

/// When something due `after` the instant expires.
fn due_at(from: Ts, after: Duration) -> Ts {
    let micros = i64::try_from(after.as_micros()).expect("a test duration fits in microseconds");
    let due_at = from
        .unix_micros()
        .checked_add(micros)
        .expect("a test entry is due inside the backend time range");
    Ts::try_from(due_at).expect("a test entry is due after the Unix epoch")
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

    async fn register(&self, r: Registration) -> Result<RegId> {
        self.record(FakeCall::Register(r.clone()));
        self.apply_register(r)
    }

    async fn renew(&self, session: &SessionId, regs: &[RegRenewal]) -> Result<Vec<LeaseState>> {
        self.record(FakeCall::Renew {
            session: session.clone(),
            regs: regs.to_vec(),
        });
        self.apply_renew(session, regs)
    }

    async fn deregister(&self, reg_id: &RegId) -> Result<()> {
        self.record(FakeCall::Deregister { reg_id: *reg_id });
        self.state().registrations.remove(reg_id);
        Ok(())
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

    async fn claim_invocations(&self, c: ClaimRequest) -> Result<Vec<Invocation>> {
        self.record(FakeCall::ClaimInvocations(c.clone()));
        self.apply_claim(&c)
    }

    async fn complete(&self, a: &AttemptRef, r: AttemptResult, next: Next) -> Result<Completion> {
        self.record(FakeCall::Complete {
            attempt: a.clone(),
            result: r.clone(),
            next: next.clone(),
        });
        self.apply_complete(a, r, &next)
    }

    async fn resolve(&self, r: Resolve) -> Result<Transition> {
        self.record(FakeCall::Resolve(r.clone()));
        self.apply_resolve(&r)
    }

    async fn progress(&self, p: &[AttemptProgress]) -> Result<Vec<AttemptState>> {
        self.record(FakeCall::Progress(p.to_vec()));
        self.apply_progress(p)
    }

    async fn cancel(&self, _s: CallSelector, _c: CancelRequest) -> Result<CancelResult> {
        self.refused("cancel")
    }

    async fn call(&self, id: &CallId) -> Result<Option<CallRecord>> {
        self.record(FakeCall::Call { call_id: *id });
        if failing(&mut self.state(), FailingMethod::Call) {
            return scripted(|source| BackendError::NotExecuted { source });
        }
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
