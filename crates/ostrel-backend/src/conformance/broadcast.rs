//! Broadcast: one branch per group, each a unicast call of its own, and the counting rule of the Collect Policy
//! that decides the call from the ends of its branches, in the step that ends the branch that decides it.

mod branch_deadline;
mod branch_results;
mod forwarded_token;
mod progress;

pub use self::forwarded_token::{
    f353_a_broadcast_hands_its_token_to_every_branch_and_deletes_it_when_the_call_becomes_terminal,
    f356_a_claim_of_a_branch_sent_again_hands_out_the_token_while_the_broadcast_runs_and_none_once_it_ended,
    f358_a_claim_of_a_branch_that_ended_hands_out_no_token_while_another_branch_still_runs,
};

pub use self::branch_deadline::{
    f316_at_the_call_deadline_the_pending_end_of_another_attempt_of_a_branch_that_is_no_result_becomes_deadline_exceeded,
    f317_at_the_call_deadline_the_pending_end_of_another_attempt_of_a_branch_that_is_a_produced_result_stays,
    f318_one_microsecond_before_the_call_deadline_the_end_of_the_stopping_attempt_ends_the_branch_with_the_end_of_another_attempt,
};
pub use self::branch_results::{
    f232_the_results_of_the_branches_that_ended_are_readable_while_the_broadcast_runs_in_the_order_of_the_dispatch,
    f233_a_branch_that_retried_is_read_once_with_its_final_outcome_and_not_while_it_backs_off,
    f234_once_the_collect_is_decided_the_read_is_the_decided_snapshot_which_a_late_result_does_not_change,
    f235_a_call_that_is_not_a_dispatched_broadcast_has_no_ended_branch_and_an_unknown_call_has_no_record,
    f236_a_response_over_the_cached_result_limit_is_read_whole_and_a_branch_end_announces_itself_on_the_call_channel,
    f237_the_step_that_decides_a_broadcast_announces_the_call_once_whether_or_not_a_branch_ended,
    f238_a_branch_read_before_the_decision_has_the_outcome_and_the_response_the_decision_and_the_stored_result_carry,
    f242_the_groups_a_reader_already_has_are_not_read_again_and_the_rest_keep_their_order,
};
pub use self::progress::{
    f239_the_progress_a_broadcast_records_is_the_latest_report_of_any_of_its_branches,
    f240_a_branch_that_retries_keeps_the_report_it_made_until_its_new_attempt_reports,
    f241_a_stopping_attempt_and_a_branch_the_decision_stopped_still_report_and_an_ended_attempt_does_not,
    f243_one_progress_call_announces_a_call_once_however_many_of_its_branches_reported,
    f244_the_events_of_a_channel_arrive_in_the_order_their_publishing_calls_returned,
    f280_the_branches_of_a_broadcast_that_report_with_one_id_make_two_reports,
};

use crate::conformance::samples::SampleDeadline as _;
use std::collections::{HashMap, HashSet};
use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_gateway_proto::identifiers::{AttemptRef, Branch, CallId, OpId};
use ostrel_gateway_proto::ostrel::Dispatch;
use ostrel_gateway_proto::ostrel::gateway::v1::{BranchResult, Executed, Outcome, OutcomeCode};
use ostrel_proto::ostrel::internal::v1::policy_snapshot::GroupLimits;
use ostrel_values::{NodeId, Ts};

use super::cancellation::{of_attempt, timers};
use super::dedup::{TERMS, concurrently, keyed_with, record};
use super::events::next_event;
use super::quotas::{admit_under, slots, throttled};
use super::retrying::{
    BACKOFF, attempt_of_moved, by_id, call_of_moved, cancel_request, claim_one, claimed_of,
    deadline_of, fail, number, of_unclaimed, queue_expired, timed_out,
};
use super::samples::{
    ATTEMPT_LEASE_TTL, attempt_span_id, branches_to, claim_request, dispatch_to, earlier,
    first_branch_span_id, group, later, new_call, op, redelivery_until, registration, session,
};
use super::scenarios::{
    app_error, attempt_outcome, call_outcome, entries_due_for, ok_result, record_of,
    with_declared_error, with_detail_code,
};
use super::{
    BackendFactory, ConformanceError, ConformanceFixture, FaultyBackend, conformance_start,
};
use crate::types::{
    Admission, AttemptMove, AttemptPhase, AttemptResult, BranchRecord, CallMove, CallRecord,
    CallState, CancelResult, Channel, ClaimId, ClaimRequest, Claimed, CollectRule, Completion,
    DecidedOutcome, DedupRecordState, DispatchSpec, Event, EventStream, ExpiryKind, ExpirySubject,
    Invocation, Made, Moved, NewCall, Next, Registration, ResolveReason, Target, Transition,
};
use crate::{Backend, BackendError};

const SECOND: Duration = Duration::from_secs(1);
const COLLECT_SATISFIED: &str = "COLLECT_SATISFIED";

pub(super) fn alerts() -> OpId {
    op("acme.alerts.v1.Alerts/Raise")
}

/// A new call of [`alerts`] whose policy dispatches to every group.
pub(super) fn broadcast_call(at: Ts) -> NewCall {
    let mut call = new_call(&alerts(), at);
    if let Some(policy) = call.record.policy.as_mut() {
        policy.dispatch = Dispatch::Broadcast.into();
    }
    call
}

/// A move of a Broadcast call of [`alerts`] admitted at [`conformance_start`].
fn call_moved(left: CallState, entered: CallState, outcome: Option<Outcome>) -> CallMove {
    call_of_moved(alerts(), conformance_start(), left, entered, outcome)
}

/// A move of an attempt of a call of [`alerts`], in the group of its branch.
fn attempt_moved(
    attempt: &AttemptRef,
    left: AttemptPhase,
    entered: AttemptPhase,
    outcome: Option<Outcome>,
) -> AttemptMove {
    attempt_of_moved(alerts(), attempt, left, entered, outcome)
}

fn with_limit(mut call: NewCall, limit: u32) -> NewCall {
    if let Some(policy) = call.record.policy.as_mut() {
        policy.group_max_in_flight = Some(GroupLimits {
            default_limit: Some(limit),
            per_group: HashMap::new(),
        });
    }
    call
}

fn as_broadcast(mut call: NewCall) -> NewCall {
    if let Some(policy) = call.record.policy.as_mut() {
        policy.dispatch = Dispatch::Broadcast.into();
    }
    call
}

fn quorum(votes: u32) -> Result<CollectRule, ConformanceError> {
    NonZeroU32::new(votes)
        .map(CollectRule::Quorum)
        .ok_or(ConformanceError::Setup {
            what: "a quorum is positive",
        })
}

fn branch_of_group(name: &str) -> Branch {
    Branch::Group(group(name))
}

pub(super) fn broadcast_to(
    names: &[&str],
    rule: Option<CollectRule>,
    queue_expires_at: Ts,
) -> DispatchSpec {
    DispatchSpec {
        target: Target::Broadcast {
            branches: branches_to(names.iter().map(|name| group(name)).collect()),
        },
        collect: rule,
        ..dispatch_to(&group("unused"), queue_expires_at)
    }
}

/// A branch retried in its own group.
pub(super) fn retry_branch(name: &str, attempt: u32, queue_expires_at: Ts) -> DispatchSpec {
    DispatchSpec {
        target: Target::Group {
            span_id: attempt_span_id(),
            branch: branch_of_group(name),
            group: group(name),
        },
        attempt: number(attempt),
        ..dispatch_to(&group(name), queue_expires_at)
    }
}

/// A Broadcast admitted and dispatched, with a responder in each of its groups.
struct Fleet {
    call: NewCall,
    responders: Vec<(String, Registration)>,
}

impl Fleet {
    fn call_id(&self) -> CallId {
        self.call.call_id
    }

    fn responder(&self, name: &str) -> Result<&Registration, ConformanceError> {
        self.responders
            .iter()
            .find(|(group_name, _)| group_name == name)
            .map(|(_, responder)| responder)
            .ok_or(ConformanceError::Setup {
                what: "the fleet has a responder in the group",
            })
    }

    fn attempt(&self, name: &str, attempt: u32) -> AttemptRef {
        AttemptRef {
            call_id: self.call.call_id,
            branch: branch_of_group(name),
            attempt: number(attempt),
        }
    }

    fn claim_id(name: &str, label: &str) -> String {
        format!("claim-{name}-{label}")
    }

    /// The first claim of the responder of group `name`, as its node sends it again after a lost reply.
    fn first_claim(&self, name: &str) -> Result<ClaimRequest, ConformanceError> {
        Ok(claim_request(
            self.responder(name)?,
            &Self::claim_id(name, "first"),
            1,
        ))
    }

    async fn claim<B: Backend>(
        &self,
        backend: &FaultyBackend<B>,
        name: &str,
        label: &str,
    ) -> Result<Invocation, ConformanceError> {
        claim_one(
            backend,
            self.responder(name)?,
            &Self::claim_id(name, label),
            ATTEMPT_LEASE_TTL,
        )
        .await?
        .ok_or(ConformanceError::Setup {
            what: "the responder claims its branch",
        })
    }

    async fn claim_all<B: Backend>(
        &self,
        backend: &FaultyBackend<B>,
        names: &[&str],
    ) -> Result<(), ConformanceError> {
        for name in names {
            self.claim(backend, name, "first").await?;
        }
        Ok(())
    }

    async fn finish<B: Backend>(
        &self,
        backend: &FaultyBackend<B>,
        name: &str,
        result: AttemptResult,
    ) -> Result<Completion, ConformanceError> {
        Ok(backend
            .complete(&self.attempt(name, 1), result, Next::Final)
            .await?)
    }

    async fn record<B: Backend>(
        &self,
        backend: &FaultyBackend<B>,
    ) -> Result<CallRecord, ConformanceError> {
        record_of(backend, &self.call.call_id).await
    }
}

/// Admits `call`, puts a responder in each of `names` and dispatches a Broadcast to them under `rule`.
async fn start_call<B: Backend>(
    fixture: &ConformanceFixture<B>,
    call: NewCall,
    names: &[&str],
    rule: CollectRule,
) -> Result<Fleet, ConformanceError> {
    start_call_from(fixture, call, names, rule, None).await
}

/// `start_call` with the invocations of the branches leaving their queues at `queue_until`.
async fn start_call_until<B: Backend>(
    fixture: &ConformanceFixture<B>,
    call: NewCall,
    names: &[&str],
    rule: CollectRule,
    queue_until: Ts,
) -> Result<Fleet, ConformanceError> {
    start_call_from(fixture, call, names, rule, Some(queue_until)).await
}

/// Starts the Broadcast; the queues end at `queue_until`, or at the deadline the admission answered for `call`.
async fn start_call_from<B: Backend>(
    fixture: &ConformanceFixture<B>,
    call: NewCall,
    names: &[&str],
    rule: CollectRule,
    queue_until: Option<Ts>,
) -> Result<Fleet, ConformanceError> {
    let backend = fixture.backend();
    backend.admit(call.clone()).await?;
    let queue_until = queue_until.unwrap_or_else(|| call.deadline());
    let mut responders = Vec::new();
    for name in names {
        let responder = registration(
            &session(&format!("{name}-session")),
            NodeId::generate(),
            &group(name),
            std::slice::from_ref(&call.op),
        );
        backend.register(responder.clone()).await?;
        responders.push(((*name).to_owned(), responder));
    }
    let dispatched = backend
        .dispatch(&call.call_id, broadcast_to(names, Some(rule), queue_until))
        .await?;
    assert!(
        matches!(dispatched, Transition::Applied(_)),
        "the Broadcast is dispatched: {dispatched:?}"
    );
    Ok(Fleet { call, responders })
}

async fn start<B: Backend>(
    fixture: &ConformanceFixture<B>,
    names: &[&str],
    rule: CollectRule,
) -> Result<Fleet, ConformanceError> {
    let call = broadcast_call(fixture.backend().now().await?);
    start_call(fixture, call, names, rule).await
}

fn branch<'a>(record: &'a CallRecord, name: &str) -> Result<&'a BranchRecord, ConformanceError> {
    record
        .branches
        .iter()
        .find(|candidate| candidate.branch == branch_of_group(name))
        .ok_or(ConformanceError::Setup {
            what: "the call has a branch of the group",
        })
}

/// The outcome of a branch of the call: its code and details, the attempts it made and whether it executed.
fn of_branch(call_id: CallId, code: OutcomeCode, executed: Executed, attempts: u32) -> Outcome {
    call_outcome(call_id, code, executed, attempts)
}

fn collect_cancelled(call_id: CallId, executed: Executed, attempts: u32) -> Outcome {
    with_detail_code(
        of_branch(call_id, OutcomeCode::Cancelled, executed, attempts),
        COLLECT_SATISFIED,
    )
}

fn result_of(name: &str, outcome: Outcome, payload: &str) -> BranchResult {
    BranchResult {
        group: name.to_owned(),
        outcome: Some(outcome),
        payload: payload.as_bytes().to_vec(),
    }
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "every caller compares it with the record's optional decided outcome"
)]
fn snapshot(outcome: Outcome, branches: Vec<BranchResult>) -> Option<DecidedOutcome> {
    Some(DecidedOutcome { outcome, branches })
}

/// How many results of the decided outcome are `OK`.
fn decided_ok_count(decided: Option<&DecidedOutcome>) -> usize {
    decided
        .iter()
        .flat_map(|d| &d.branches)
        .filter(|result| {
            result
                .outcome
                .as_ref()
                .is_some_and(|outcome| outcome.code() == OutcomeCode::Ok)
        })
        .count()
}

fn set(subjects: Vec<(ExpiryKind, ExpirySubject)>) -> HashSet<(ExpiryKind, ExpirySubject)> {
    subjects.into_iter().collect()
}

pub async fn f41_a_broadcast_collects_by_all_first_ok_and_quorum_with_their_early_exits<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    f41_all(factory).await?;
    f41_first_ok(factory).await?;
    f41_quorum_reached(factory).await?;
    f41_quorum_impossible(factory).await?;
    f41_in_parallel(factory).await
}

async fn f41_all<F: BackendFactory>(factory: &F) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start(&fixture, &["eu", "us", "ap"], CollectRule::All).await?;
    let id = fleet.call_id();
    fleet.claim_all(backend, &["eu", "us", "ap"]).await?;

    fleet.finish(backend, "eu", ok_result("e")).await?;
    fleet.finish(backend, "us", app_error(false)).await?;
    let before = fleet.record(backend).await?;
    assert_eq!(before.decided_outcome, None, "ALL waits for every branch");
    assert_eq!(before.outcome, None);
    assert_eq!(before.state, CallState::Running);
    assert_eq!(before.collect, Some(CollectRule::All));

    let Completion::Accepted { is_final, moved } =
        fleet.finish(backend, "ap", ok_result("a")).await?
    else {
        return Err(ConformanceError::Setup {
            what: "the last branch's result is accepted",
        });
    };
    assert!(is_final, "the result made its branch final");
    assert_eq!(
        moved
            .attempts
            .iter()
            .map(|m| m.attempt.clone())
            .collect::<Vec<_>>(),
        vec![fleet.attempt("ap", 1)],
        "the move names the branch it ended"
    );
    let incomplete = of_branch(id, OutcomeCode::Incomplete, Executed::Yes, 3);
    let after = fleet.record(backend).await?;
    assert_eq!(
        after.decided_outcome,
        snapshot(
            incomplete.clone(),
            vec![
                result_of("eu", of_branch(id, OutcomeCode::Ok, Executed::Yes, 1), "e"),
                result_of(
                    "us",
                    with_declared_error(
                        of_branch(id, OutcomeCode::AppError, Executed::Yes, 1),
                        false
                    ),
                    ""
                ),
                result_of("ap", of_branch(id, OutcomeCode::Ok, Executed::Yes, 1), "a"),
            ]
        ),
        "one failed branch makes ALL INCOMPLETE once every branch is terminal, with every branch's result"
    );
    assert_eq!(after.state, CallState::Completed);
    assert_eq!(after.outcome, Some(incomplete));

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start(&fixture, &["eu", "us"], CollectRule::All).await?;
    fleet.claim_all(backend, &["eu", "us"]).await?;
    fleet.finish(backend, "eu", ok_result("e")).await?;
    fleet.finish(backend, "us", ok_result("u")).await?;
    assert_eq!(
        fleet.record(backend).await?.outcome,
        Some(call_outcome(
            fleet.call_id(),
            OutcomeCode::Ok,
            Executed::Yes,
            2
        )),
        "ALL is OK when every branch is OK"
    );
    Ok(())
}

async fn f41_first_ok<F: BackendFactory>(factory: &F) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start(&fixture, &["eu", "us", "ap", "sa"], CollectRule::FirstOk).await?;
    let id = fleet.call_id();
    fleet.claim_all(backend, &["eu", "us", "ap"]).await?;
    let mut node_events = backend
        .subscribe(&[Channel::Node(fleet.responder("ap")?.node_id)])
        .await?;

    fleet.finish(backend, "eu", app_error(false)).await?;
    assert_eq!(
        fleet.record(backend).await?.decided_outcome,
        None,
        "a failed branch does not decide FIRST_OK"
    );
    fleet.finish(backend, "us", ok_result("u")).await?;

    let decided_at = fixture.backend().now().await?;
    let record = fleet.record(backend).await?;
    let ok = of_branch(id, OutcomeCode::Ok, Executed::Yes, 4);
    assert_eq!(
        record.decided_outcome,
        snapshot(
            ok.clone(),
            vec![
                result_of(
                    "eu",
                    with_declared_error(
                        of_branch(id, OutcomeCode::AppError, Executed::Yes, 1),
                        false
                    ),
                    ""
                ),
                result_of("us", of_branch(id, OutcomeCode::Ok, Executed::Yes, 1), "u"),
                result_of("ap", collect_cancelled(id, Executed::Unknown, 1), ""),
                result_of("sa", collect_cancelled(id, Executed::No, 1), ""),
            ]
        ),
        "the first OK decides OK with the branches still running as cancelled by the collect"
    );
    assert_eq!(
        record.outcome, None,
        "the call completes when every branch is terminal"
    );
    assert_eq!(record.state, CallState::Running);
    let running = branch(&record, "ap")?;
    assert_eq!(
        running.pending_outcome,
        Some(collect_cancelled(id, Executed::Unknown, 1))
    );
    assert_eq!(
        running.attempts.first().and_then(|a| a.stopping.clone()),
        Some(crate::types::StoppingMark {
            reason: COLLECT_SATISFIED.to_owned(),
            since: decided_at,
        }),
        "the running branch's attempt is stopping for the collect"
    );
    let queued = branch(&record, "sa")?;
    assert_eq!(queued.state, CallState::Completed);
    assert_eq!(
        queued.outcome,
        Some(collect_cancelled(id, Executed::No, 1)),
        "a queued branch is cancelled with executed NO, at once"
    );
    f41_first_ok_tells_and_deletes(&fixture, &fleet, &mut node_events).await?;
    f41_first_ok_ends(backend, &fleet, ok).await
}

async fn f41_first_ok_tells_and_deletes<B: Backend>(
    fixture: &ConformanceFixture<B>,
    fleet: &Fleet,
    node_events: &mut EventStream,
) -> Result<(), ConformanceError> {
    let backend = fixture.backend();
    let id = fleet.call_id();
    assert_eq!(
        next_event(node_events).await?,
        Event::CancelAttempt {
            attempt: fleet.attempt("ap", 1),
            reason: COLLECT_SATISFIED.to_owned(),
        },
        "the node of the running branch is told to cancel"
    );
    let sa = fleet.responder("sa")?;
    assert_eq!(
        claim_one(backend, sa, "sa-late", ATTEMPT_LEASE_TTL).await?,
        None,
        "the queued branch's invocation was deleted"
    );
    let due = entries_due_for(
        fixture,
        id,
        super::scenarios::long_after_deadline(&fleet.call),
    )
    .await?;
    assert!(
        !due.contains(&(
            ExpiryKind::Queue,
            ExpirySubject::Attempt(fleet.attempt("sa", 1))
        )),
        "and so is its Queue entry: {due:?}"
    );
    Ok(())
}

async fn f41_first_ok_ends<B: Backend>(
    backend: &FaultyBackend<B>,
    fleet: &Fleet,
    ok: Outcome,
) -> Result<(), ConformanceError> {
    let id = fleet.call_id();
    let Completion::Accepted { is_final, .. } = fleet
        .finish(backend, "ap", AttemptResult::Cancelled)
        .await?
    else {
        return Err(ConformanceError::Setup {
            what: "the cancel acknowledgement is accepted",
        });
    };
    assert!(is_final);
    let done = fleet.record(backend).await?;
    assert_eq!(done.state, CallState::Completed);
    assert_eq!(done.outcome, Some(ok), "the decided outcome is the call's");
    assert_eq!(
        branch(&done, "ap")?.outcome,
        Some(collect_cancelled(id, Executed::Unknown, 1))
    );
    Ok(())
}

async fn f41_quorum_reached<F: BackendFactory>(factory: &F) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start(&fixture, &["eu", "us", "ap"], quorum(2)?).await?;
    let id = fleet.call_id();
    fleet.claim_all(backend, &["eu", "us", "ap"]).await?;
    fleet.finish(backend, "eu", ok_result("e")).await?;
    fleet.finish(backend, "us", app_error(false)).await?;
    assert_eq!(
        fleet.record(backend).await?.decided_outcome,
        None,
        "one OK and one branch still running can reach a quorum of two"
    );
    fleet.finish(backend, "ap", ok_result("a")).await?;
    let record = fleet.record(backend).await?;
    assert_eq!(
        record.outcome,
        Some(call_outcome(id, OutcomeCode::Ok, Executed::Yes, 3)),
        "two OK branches reach the quorum, and every branch is terminal"
    );

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start(&fixture, &["eu", "us", "ap"], quorum(2)?).await?;
    fleet.claim_all(backend, &["eu", "us", "ap"]).await?;
    fleet.finish(backend, "eu", ok_result("e")).await?;
    fleet.finish(backend, "us", ok_result("u")).await?;
    let record = fleet.record(backend).await?;
    assert_eq!(
        decided_ok_count(record.decided_outcome.as_ref()),
        2,
        "the quorum decided at the second OK"
    );
    assert_eq!(
        branch(&record, "ap")?.pending_outcome,
        Some(collect_cancelled(fleet.call_id(), Executed::Unknown, 1)),
        "the branch left running is cancelled by the collect"
    );
    Ok(())
}

async fn f41_quorum_impossible<F: BackendFactory>(factory: &F) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start(&fixture, &["eu", "us", "ap"], quorum(3)?).await?;
    let id = fleet.call_id();
    fleet.claim_all(backend, &["eu", "us"]).await?;
    fleet.finish(backend, "eu", app_error(false)).await?;
    let record = fleet.record(backend).await?;
    assert_eq!(
        record.decided_outcome,
        snapshot(
            of_branch(id, OutcomeCode::Incomplete, Executed::Yes, 3),
            vec![
                result_of(
                    "eu",
                    with_declared_error(
                        of_branch(id, OutcomeCode::AppError, Executed::Yes, 1),
                        false
                    ),
                    ""
                ),
                result_of("us", collect_cancelled(id, Executed::Unknown, 1), ""),
                result_of("ap", collect_cancelled(id, Executed::No, 1), ""),
            ]
        ),
        "a quorum of three cannot be reached once one branch failed: INCOMPLETE at once, the rest cancelled"
    );

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start(&fixture, &["eu", "us", "ap"], quorum(2)?).await?;
    fleet.claim_all(backend, &["eu", "us", "ap"]).await?;
    fleet.finish(backend, "eu", app_error(false)).await?;
    assert_eq!(
        fleet.record(backend).await?.decided_outcome,
        None,
        "one failure leaves a quorum of two reachable"
    );
    fleet.finish(backend, "us", app_error(false)).await?;
    let record = fleet.record(backend).await?;
    assert_eq!(
        record.decided_outcome.map(|decided| decided.outcome.code()),
        Some(OutcomeCode::Incomplete),
        "the second failure leaves one OK at most"
    );
    Ok(())
}

async fn f41_in_parallel<F: BackendFactory>(factory: &F) -> Result<(), ConformanceError> {
    const NAMES: [&str; 12] = [
        "g01", "g02", "g03", "g04", "g05", "g06", "g07", "g08", "g09", "g10", "g11", "g12",
    ];
    for (rule, ok_in_snapshot, code) in [
        (CollectRule::FirstOk, 1, OutcomeCode::Ok),
        (quorum(5)?, 5, OutcomeCode::Ok),
        (CollectRule::All, 12, OutcomeCode::Ok),
    ] {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let fleet = start(&fixture, &NAMES, rule).await?;
        fleet.claim_all(backend, &NAMES).await?;
        let answers = concurrently(
            NAMES
                .iter()
                .map(|name| fleet.finish(backend, name, ok_result(name)))
                .collect(),
        )
        .await;
        for answer in answers {
            assert!(
                matches!(answer?, Completion::Accepted { is_final: true, .. }),
                "every branch's OK is accepted and ends its branch"
            );
        }
        let record = fleet.record(backend).await?;
        assert_eq!(
            decided_ok_count(record.decided_outcome.as_ref()),
            ok_in_snapshot,
            "{rule:?}: the decision counted exactly its OK branches under parallel ends"
        );
        assert_eq!(
            record.decided_outcome.as_ref().map(|d| d.outcome.code()),
            Some(code)
        );
        assert_eq!(record.state, CallState::Completed);
        assert_eq!(
            record.outcome,
            record.decided_outcome.map(|decided| decided.outcome),
            "the decided outcome is the call's"
        );
    }
    Ok(())
}

pub async fn f172_a_broadcast_dispatch_makes_one_branch_per_group_each_claimed_in_its_own_group<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = broadcast_call(conformance_start());
    backend.admit(call.clone()).await?;
    let mut responders = Vec::new();
    for name in ["eu", "us", "ap"] {
        let responder = registration(
            &session(&format!("{name}-session")),
            NodeId::generate(),
            &group(name),
            std::slice::from_ref(&call.op),
        );
        backend.register(responder.clone()).await?;
        responders.push((name.to_owned(), responder));
    }
    let fleet = Fleet {
        call: call.clone(),
        responders,
    };
    let dispatched_at = backend.now().await?;
    let dispatched = backend
        .dispatch(
            &call.call_id,
            broadcast_to(&["eu", "us"], Some(CollectRule::All), call.deadline()),
        )
        .await?;
    let Transition::Applied(moved) = dispatched else {
        return Err(ConformanceError::Setup {
            what: "the Broadcast is dispatched",
        });
    };
    assert_eq!(moved.made, Made::New);
    assert_eq!(
        moved.call,
        call_moved(CallState::Admitted, CallState::Queued, None)
    );
    let queued = |name: &str| BranchRecord {
        scheduled_retries: Vec::new(),
        dispatched: vec![crate::types::DispatchedAttempt {
            attempt: number(1),
            span_id: first_branch_span_id(&group(name)),
            queued_at: dispatched_at,
            unclaimed_end: None,
        }],
        branch: branch_of_group(name),
        state: CallState::Queued,
        current_attempt: number(1),
        retries: 0,
        redeliveries: 0,
        pending_outcome: None,
        outcome: None,
        attempts: Vec::new(),
        queued_group: Some(group(name)),
        passed_over: Vec::new(),
    };
    let record = fleet.record(backend).await?;
    assert_eq!(record.state, CallState::Queued);
    assert_eq!(record.collect, Some(CollectRule::All));
    assert_eq!(record.decided_outcome, None);
    assert_eq!(
        record.branches,
        vec![queued("eu"), queued("us")],
        "one queued branch per group, in the order the dispatch names them"
    );
    f172_queue_entries(factory).await?;

    f172_claims(backend, &fleet).await
}

async fn f172_queue_entries<F: BackendFactory>(factory: &F) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start(&fixture, &["eu", "us"], CollectRule::All).await?;
    fixture.clock().set(fleet.call.deadline())?;
    assert_eq!(
        set(claimed_of(backend, ExpiryKind::Queue).await?),
        set(vec![
            (
                ExpiryKind::Queue,
                ExpirySubject::Attempt(fleet.attempt("eu", 1))
            ),
            (
                ExpiryKind::Queue,
                ExpirySubject::Attempt(fleet.attempt("us", 1))
            ),
        ]),
        "each branch's invocation has a Queue entry of its own"
    );
    Ok(())
}

async fn f172_claims<B: Backend>(
    backend: &FaultyBackend<B>,
    fleet: &Fleet,
) -> Result<(), ConformanceError> {
    assert_eq!(
        backend
            .claim_invocations(claim_request(fleet.responder("ap")?, "ap-claim", 10))
            .await?,
        Claimed::default(),
        "a group that is not a branch is given nothing"
    );
    let eu = fleet.claim(backend, "eu", "first").await?;
    assert_eq!(eu.attempt_ref, fleet.attempt("eu", 1));
    assert_eq!(
        claim_one(
            backend,
            fleet.responder("eu")?,
            "eu-again",
            ATTEMPT_LEASE_TTL
        )
        .await?,
        None,
        "a group's responder is given its branch once"
    );
    let record = fleet.record(backend).await?;
    assert_eq!(record.state, CallState::Running);
    assert_eq!(branch(&record, "eu")?.state, CallState::Running);
    assert_eq!(
        branch(&record, "eu")?
            .attempts
            .first()
            .map(|a| a.group.clone()),
        Some(group("eu"))
    );
    assert_eq!(
        branch(&record, "us")?.state,
        CallState::Queued,
        "the other branch is untouched by the claim of its sibling"
    );
    let us = fleet.claim(backend, "us", "first").await?;
    assert_eq!(us.attempt_ref, fleet.attempt("us", 1));
    assert_eq!(
        us.payload, eu.payload,
        "every branch carries the call's request"
    );
    Ok(())
}

/// A branch of a Broadcast that failed and is due a retry in its own group, with the dispatch of the retry: what a
/// retry with `prefer` answers, and then the retry without it.
pub(super) async fn retry_of_a_branch_answers<F: BackendFactory>(
    factory: &F,
    prefer: Option<crate::types::InstancePreference>,
) -> Result<(Result<Transition, BackendError>, Transition), ConformanceError> {
    let retry_at = later(conformance_start(), BACKOFF);
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start(&fixture, &["eu", "us"], CollectRule::All).await?;
    fleet.claim_all(backend, &["eu", "us"]).await?;
    backend
        .complete(
            &fleet.attempt("eu", 1),
            app_error(true),
            Next::RetryAt(retry_at),
        )
        .await?;
    fixture.clock().set(retry_at)?;
    let retry = retry_branch("eu", 2, fleet.call.deadline());
    let with = backend
        .dispatch(
            &fleet.call_id(),
            DispatchSpec {
                prefer,
                ..retry.clone()
            },
        )
        .await;
    let without = backend.dispatch(&fleet.call_id(), retry).await?;
    Ok((with, without))
}

pub async fn f173_a_branch_retries_redelivers_and_stops_alone<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let retry_at = later(conformance_start(), BACKOFF);

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start(&fixture, &["eu", "us"], CollectRule::All).await?;
    fleet.claim_all(backend, &["eu", "us"]).await?;
    let ended = backend
        .complete(
            &fleet.attempt("eu", 1),
            app_error(true),
            Next::RetryAt(retry_at),
        )
        .await?;
    let Completion::Accepted { is_final, moved } = ended else {
        return Err(ConformanceError::Setup {
            what: "the retry's result is accepted",
        });
    };
    assert!(!is_final, "a retry does not end the branch");
    assert_eq!(
        moved.attempts,
        vec![attempt_moved(
            &fleet.attempt("eu", 1),
            AttemptPhase::Running,
            AttemptPhase::Ended,
            Some(with_declared_error(
                attempt_outcome(OutcomeCode::AppError, Executed::No),
                true
            )),
        )],
        "the move names the branch whose attempt ended"
    );
    let record = fleet.record(backend).await?;
    let eu = branch(&record, "eu")?;
    assert_eq!(
        (eu.state, eu.current_attempt.get(), eu.retries),
        (CallState::Backoff, 2, 1)
    );
    let us = branch(&record, "us")?;
    assert_eq!(
        (us.state, us.current_attempt.get(), us.retries),
        (CallState::Running, 1, 0)
    );
    assert!(
        us.attempts
            .iter()
            .all(|a| a.ended_at.is_none() && a.stopping.is_none()),
        "the other branch is untouched"
    );
    assert_eq!(record.state, CallState::Running);

    fixture.clock().set(retry_at)?;
    assert_eq!(
        claimed_of(backend, ExpiryKind::RetryDue).await?,
        vec![(
            ExpiryKind::RetryDue,
            ExpirySubject::Branch {
                call_id: fleet.call_id(),
                branch: branch_of_group("eu"),
            }
        )],
        "one RetryDue entry, of the branch that retries"
    );
    assert!(matches!(
        backend
            .dispatch(
                &fleet.call_id(),
                retry_branch("eu", 2, fleet.call.deadline())
            )
            .await?,
        Transition::Applied(_)
    ));
    assert_eq!(
        backend
            .dispatch(
                &fleet.call_id(),
                retry_branch("eu", 2, fleet.call.deadline())
            )
            .await?,
        Transition::Stale,
        "the branch is queued already"
    );
    let record = fleet.record(backend).await?;
    assert_eq!(branch(&record, "eu")?.state, CallState::Queued);
    assert_eq!(branch(&record, "us")?.state, CallState::Running);
    let again = claim_one(
        backend,
        fleet.responder("eu")?,
        "eu-second",
        ATTEMPT_LEASE_TTL,
    )
    .await?
    .map(|invocation| invocation.attempt_ref);
    assert_eq!(
        again,
        Some(fleet.attempt("eu", 2)),
        "the retry is the branch's attempt 2"
    );

    f173_redelivers(backend, &fleet).await?;

    f173_stop_and_retry(factory).await
}

async fn f173_redelivers<B: Backend>(
    backend: &FaultyBackend<B>,
    fleet: &Fleet,
) -> Result<(), ConformanceError> {
    let redelivered = backend
        .complete(
            &fleet.attempt("us", 1),
            app_error(true),
            redelivery_until(fleet.call.deadline()),
        )
        .await?;
    assert!(matches!(
        redelivered,
        Completion::Accepted {
            is_final: false,
            ..
        }
    ));
    let record = fleet.record(backend).await?;
    let us = branch(&record, "us")?;
    assert_eq!(
        (
            us.state,
            us.current_attempt.get(),
            us.redeliveries,
            us.retries
        ),
        (CallState::Queued, 2, 1, 0),
        "a redelivery queues the branch's next attempt in its group"
    );
    assert_eq!(
        branch(&record, "eu")?.state,
        CallState::Running,
        "and the other branch runs on"
    );

    Ok(())
}

async fn f173_stop_and_retry<F: BackendFactory>(factory: &F) -> Result<(), ConformanceError> {
    let retry_at = later(conformance_start(), Duration::from_secs(20));
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut call = broadcast_call(conformance_start());
    if let Some(policy) = call.record.policy.as_mut() {
        policy.attempt_timeout_ms = Some(10_000);
    }
    let fleet = start_call(&fixture, call, &["eu", "us"], CollectRule::All).await?;
    fleet.claim_all(backend, &["eu", "us"]).await?;
    fixture
        .clock()
        .set(later(conformance_start(), 10 * SECOND))?;
    let stopped = backend
        .resolve(timed_out(
            &fleet.attempt("eu", 1),
            Next::StopAndRetryAt(retry_at),
        ))
        .await?;
    assert!(matches!(stopped, Transition::Applied(_)), "{stopped:?}");
    let record = fleet.record(backend).await?;
    let eu = branch(&record, "eu")?;
    assert_eq!(
        (eu.state, eu.current_attempt.get()),
        (CallState::Backoff, 2)
    );
    assert!(
        eu.attempts
            .first()
            .is_some_and(|a| a.stopping.is_some() && a.ended_at.is_none()),
        "the timed out attempt stays live and stopping"
    );
    assert!(
        branch(&record, "us")?
            .attempts
            .iter()
            .all(|a| a.stopping.is_none()),
        "the other branch's attempt does not stop"
    );
    Ok(())
}

pub async fn f174_the_decided_outcome_stands_while_the_rest_of_the_branches_end<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start(&fixture, &["eu", "us"], CollectRule::FirstOk).await?;
    let id = fleet.call_id();
    fleet.claim_all(backend, &["eu", "us"]).await?;
    fleet.finish(backend, "eu", ok_result("e")).await?;
    let decided = fleet.record(backend).await?.decided_outcome;
    let outcome = of_branch(id, OutcomeCode::Ok, Executed::Yes, 2);
    assert_eq!(
        decided.as_ref().map(|d| d.outcome.clone()),
        Some(outcome.clone())
    );

    let cancelled = backend.cancel(by_id(id), cancel_request()).await?;
    let CancelResult::Finished {
        outcome: answered,
        moved,
        ..
    } = cancelled
    else {
        return Err(ConformanceError::Setup {
            what: "a decided Broadcast is finished for a cancel",
        });
    };
    assert_eq!(answered, outcome, "a cancel returns the decided outcome");
    assert_eq!(moved.made, Made::Replay, "and changes nothing");
    assert!(moved.attempts.is_empty() || moved.attempts.iter().all(|m| m.left == m.entered));

    let late = fleet.finish(backend, "us", ok_result("late")).await?;
    assert!(matches!(late, Completion::Accepted { is_final: true, .. }));
    let record = fleet.record(backend).await?;
    assert_eq!(
        branch(&record, "us")?.outcome,
        Some(of_branch(id, OutcomeCode::Ok, Executed::Yes, 1)),
        "a result after the decision is recorded on its branch"
    );
    assert_eq!(
        record.decided_outcome, decided,
        "and does not change the decision"
    );
    assert_eq!(record.outcome, Some(outcome.clone()));
    assert_eq!(record.state, CallState::Completed);
    let result = backend.result(&id).await?;
    assert_eq!(
        result.map(|stored| (stored.outcome, stored.branches)),
        decided.map(|decided| (Some(decided.outcome), decided.branches)),
        "the stored result is the decided snapshot, as delivered to the caller"
    );
    Ok(())
}

pub async fn f175_a_cancel_decides_a_broadcast_cancelled_with_its_branches<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start(&fixture, &["eu", "us"], CollectRule::All).await?;
    let id = fleet.call_id();
    fleet.claim(backend, "eu", "first").await?;

    let CancelResult::Stopping { moved, .. } = backend.cancel(by_id(id), cancel_request()).await?
    else {
        return Err(ConformanceError::Setup {
            what: "a cancel stops the running branch",
        });
    };
    assert_eq!(moved.made, Made::New);
    assert_eq!(
        moved
            .attempts
            .iter()
            .map(|m| (m.attempt.clone(), m.left, m.entered))
            .collect::<Vec<_>>(),
        vec![(
            fleet.attempt("eu", 1),
            AttemptPhase::Running,
            AttemptPhase::Stopping
        )]
    );
    let record = fleet.record(backend).await?;
    let cancelled = of_branch(id, OutcomeCode::Cancelled, Executed::Unknown, 2);
    assert_eq!(
        record.decided_outcome,
        snapshot(
            cancelled.clone(),
            vec![
                result_of(
                    "eu",
                    of_branch(id, OutcomeCode::Cancelled, Executed::Unknown, 1),
                    ""
                ),
                result_of(
                    "us",
                    of_branch(id, OutcomeCode::Cancelled, Executed::No, 1),
                    ""
                ),
            ]
        ),
        "a cancel decides CANCELLED with the branch snapshot at once"
    );
    assert_eq!(
        branch(&record, "us")?.outcome,
        Some(of_branch(id, OutcomeCode::Cancelled, Executed::No, 1)),
        "the queued branch is cancelled, executed NO"
    );
    assert_eq!(
        claim_one(
            backend,
            fleet.responder("us")?,
            "us-late",
            ATTEMPT_LEASE_TTL
        )
        .await?,
        None
    );
    let CancelResult::Finished { outcome, moved, .. } =
        backend.cancel(by_id(id), cancel_request()).await?
    else {
        return Err(ConformanceError::Setup {
            what: "a second cancel finds the Broadcast decided",
        });
    };
    assert_eq!((outcome, moved.made), (cancelled.clone(), Made::Replay));
    fleet
        .finish(backend, "eu", AttemptResult::Cancelled)
        .await?;
    let done = fleet.record(backend).await?;
    assert_eq!(
        (done.state, done.outcome),
        (CallState::Completed, Some(cancelled))
    );
    Ok(())
}

pub async fn f95_at_the_deadline_a_broadcast_is_incomplete_with_its_branches_never_a_bare_deadline_exceeded<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    f95_with_a_branch_running(factory).await?;
    f95_with_every_branch_queued(factory).await?;
    f95_after_the_policy_was_satisfied(factory).await
}

async fn f95_with_a_branch_running<F: BackendFactory>(factory: &F) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start(&fixture, &["eu", "us", "ap"], CollectRule::All).await?;
    let id = fleet.call_id();
    fleet.claim_all(backend, &["eu", "ap"]).await?;
    fleet.finish(backend, "ap", ok_result("a")).await?;

    fixture.clock().set(fleet.call.deadline())?;
    let applied = backend.resolve(deadline_of(id)).await?;
    let Transition::Applied(moved) = applied else {
        return Err(ConformanceError::Setup {
            what: "the deadline applies to a Broadcast with a running branch",
        });
    };
    assert_eq!(
        moved.call,
        call_moved(CallState::Running, CallState::Running, None)
    );
    let incomplete = of_branch(id, OutcomeCode::Incomplete, Executed::Yes, 3);
    let record = fleet.record(backend).await?;
    assert_eq!(
        record.decided_outcome,
        snapshot(
            incomplete.clone(),
            vec![
                result_of(
                    "eu",
                    of_branch(id, OutcomeCode::DeadlineExceeded, Executed::Unknown, 1),
                    ""
                ),
                result_of(
                    "us",
                    of_branch(id, OutcomeCode::DeadlineExceeded, Executed::No, 1),
                    ""
                ),
                result_of("ap", of_branch(id, OutcomeCode::Ok, Executed::Yes, 1), "a"),
            ]
        ),
        "the deadline decides INCOMPLETE with every branch as it stands, not DEADLINE_EXCEEDED"
    );
    assert_eq!(
        branch(&record, "us")?.outcome,
        Some(of_branch(
            id,
            OutcomeCode::DeadlineExceeded,
            Executed::No,
            1
        )),
        "a queued branch ends at once"
    );
    assert_eq!(
        backend.resolve(deadline_of(id)).await?,
        Transition::Stale,
        "the deadline is applied once"
    );
    fleet
        .finish(backend, "eu", AttemptResult::Cancelled)
        .await?;
    let done = fleet.record(backend).await?;
    assert_eq!(
        (done.state, done.outcome),
        (CallState::Completed, Some(incomplete))
    );
    Ok(())
}

async fn f95_with_every_branch_queued<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start(&fixture, &["eu", "us"], CollectRule::FirstOk).await?;
    let id = fleet.call_id();
    fixture.clock().set(fleet.call.deadline())?;
    let Transition::Applied(moved) = backend.resolve(deadline_of(id)).await? else {
        return Err(ConformanceError::Setup {
            what: "the deadline applies to a queued Broadcast",
        });
    };
    let incomplete = of_branch(id, OutcomeCode::Incomplete, Executed::No, 2);
    assert_eq!(
        moved.call,
        call_moved(CallState::Queued, CallState::Completed, Some(incomplete)),
        "with no branch running the Broadcast completes INCOMPLETE at once"
    );
    Ok(())
}

async fn f95_after_the_policy_was_satisfied<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start(&fixture, &["eu", "us"], CollectRule::FirstOk).await?;
    let id = fleet.call_id();
    fleet.claim_all(backend, &["eu", "us"]).await?;
    fleet.finish(backend, "eu", ok_result("e")).await?;
    let decided = fleet.record(backend).await?.decided_outcome;
    fixture.clock().set(fleet.call.deadline())?;
    backend.resolve(deadline_of(id)).await?;
    assert_eq!(
        fleet.record(backend).await?.decided_outcome,
        decided,
        "a Broadcast the policy satisfied stays decided OK at the deadline"
    );
    fleet
        .finish(backend, "us", AttemptResult::Cancelled)
        .await?;
    assert_eq!(
        fleet.record(backend).await?.outcome,
        Some(of_branch(id, OutcomeCode::Ok, Executed::Yes, 2))
    );
    Ok(())
}

/// The Broadcast clause of the deletion of a queued invocation: a branch that ends takes its own with it.
pub(super) async fn f75_for_a_branch<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = broadcast_call(conformance_start());
    backend.admit(call.clone()).await?;
    let mut responders = Vec::new();
    for name in ["eu", "us", "ap"] {
        let responder = registration(
            &session(&format!("{name}-session")),
            NodeId::generate(),
            &group(name),
            std::slice::from_ref(&call.op),
        );
        backend.register(responder.clone()).await?;
        responders.push((name.to_owned(), responder));
    }
    let queue_expires_at = later(conformance_start(), 10 * SECOND);
    backend
        .dispatch(
            &call.call_id,
            broadcast_to(
                &["eu", "us", "ap"],
                Some(CollectRule::All),
                queue_expires_at,
            ),
        )
        .await?;
    let fleet = Fleet { call, responders };
    fleet.claim(backend, "eu", "first").await?;
    fixture.clock().set(queue_expires_at)?;
    let expired = backend
        .resolve(queue_expired(
            &fleet.attempt("us", 1),
            OutcomeCode::Overloaded,
            Next::Final,
        ))
        .await?;
    assert!(matches!(expired, Transition::Applied(_)), "{expired:?}");
    let record = fleet.record(backend).await?;
    assert_eq!(
        branch(&record, "us")?.outcome,
        Some(of_branch(
            fleet.call_id(),
            OutcomeCode::Overloaded,
            Executed::No,
            1
        ))
    );
    assert_eq!(branch(&record, "ap")?.state, CallState::Queued);
    assert_eq!(
        claim_one(
            backend,
            fleet.responder("us")?,
            "us-late",
            ATTEMPT_LEASE_TTL
        )
        .await?,
        None,
        "the ended branch's invocation was deleted"
    );
    let due = entries_due_for(&fixture, fleet.call_id(), queue_expires_at).await?;
    assert!(
        !due.contains(&(
            ExpiryKind::Queue,
            ExpirySubject::Attempt(fleet.attempt("us", 1))
        )),
        "and so was its Queue entry: {due:?}"
    );
    assert!(
        due.contains(&(
            ExpiryKind::Queue,
            ExpirySubject::Attempt(fleet.attempt("ap", 1))
        )),
        "while the queued sibling keeps its own: {due:?}"
    );
    Ok(())
}

/// The Broadcast clause of the group's set of running attempts: every end of a branch's attempt gives its place back.
pub(super) async fn f71_after_the_ends_of_a_branch<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = with_limit(broadcast_call(conformance_start()), 1);
    let fleet = start_call(&fixture, call, &["eu", "us"], CollectRule::FirstOk).await?;
    fleet.claim_all(backend, &["eu", "us"]).await?;

    assert_eq!(
        probe(backend, &fleet.call.op, "eu").await?,
        0,
        "the branch's attempt holds the one place of its group"
    );
    fleet.finish(backend, "eu", ok_result("e")).await?;
    assert_eq!(
        probe(backend, &fleet.call.op, "eu").await?,
        1,
        "the branch's winning result gave its place back"
    );
    assert_eq!(
        probe(backend, &fleet.call.op, "us").await?,
        0,
        "the branch the collect is stopping holds its place until it ends"
    );
    fleet
        .finish(backend, "us", AttemptResult::Cancelled)
        .await?;
    assert_eq!(
        probe(backend, &fleet.call.op, "us").await?,
        1,
        "the cancel acknowledgement of the stopping branch gave its place back"
    );
    Ok(())
}

/// How many invocations a new responder of `name` is given when a unicast call of `op` waits in the group: none
/// while the group's one place is taken.
async fn probe<B: Backend>(
    backend: &FaultyBackend<B>,
    op: &OpId,
    name: &str,
) -> Result<usize, ConformanceError> {
    let waiting = with_limit(new_call(op, conformance_start()), 1);
    backend.admit(waiting.clone()).await?;
    backend
        .dispatch(
            &waiting.call_id,
            dispatch_to(&group(name), waiting.deadline()),
        )
        .await?;
    let prober = registration(
        &session(&format!("prober-{name}-{}", waiting.call_id)),
        NodeId::generate(),
        &group(name),
        std::slice::from_ref(op),
    );
    backend.register(prober.clone()).await?;
    let taken = backend
        .claim_invocations(claim_request(
            &prober,
            &format!("probe-{name}-{}", waiting.call_id),
            5,
        ))
        .await?;
    Ok(taken.invocations.len())
}

pub async fn f176_dispatch_rejects_the_targets_a_broadcast_cannot_take<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = broadcast_call(conformance_start());
    backend.admit(call.clone()).await?;
    let deadline = call.deadline();
    let unicast_to_eu = dispatch_to(&group("eu"), deadline);
    let invalid = [
        (
            "a Broadcast to no group",
            broadcast_to(&[], Some(CollectRule::All), deadline),
        ),
        (
            "a group named twice",
            broadcast_to(&["eu", "eu"], Some(CollectRule::All), deadline),
        ),
        (
            "a Broadcast with no Collect Policy",
            broadcast_to(&["eu", "us"], None, deadline),
        ),
        (
            "a quorum above the number of branches",
            broadcast_to(&["eu", "us"], Some(quorum(3)?), deadline),
        ),
        ("a unicast target for a Broadcast", unicast_to_eu.clone()),
        (
            "the unassigned queue for a Broadcast",
            DispatchSpec {
                target: Target::Unassigned {
                    span_id: attempt_span_id(),
                    allowed_groups: None,
                },
                ..unicast_to_eu.clone()
            },
        ),
        (
            "a branch the call does not have",
            retry_branch("eu", 1, deadline),
        ),
        (
            "a branch retried in another group",
            DispatchSpec {
                target: Target::Group {
                    span_id: attempt_span_id(),
                    branch: branch_of_group("eu"),
                    group: group("us"),
                },
                ..unicast_to_eu.clone()
            },
        ),
        (
            "a Collect Policy with a branch target",
            DispatchSpec {
                collect: Some(CollectRule::All),
                ..retry_branch("eu", 1, deadline)
            },
        ),
    ];
    for (what, spec) in invalid {
        let rejected = backend.dispatch(&call.call_id, spec).await;
        assert!(
            matches!(rejected, Err(BackendError::Invalid { .. })),
            "{what} is invalid: {rejected:?}"
        );
    }
    let record = record_of(backend, &call.call_id).await?;
    assert_eq!(record.state, CallState::Admitted, "nothing was written");
    assert_eq!(
        record
            .branches
            .iter()
            .map(|branch| (branch.branch.clone(), branch.state, branch.attempts.len()))
            .collect::<Vec<_>>(),
        vec![(Branch::Unicast, CallState::Admitted, 0)],
        "the call is still the one branch it was admitted as"
    );
    assert_eq!(record.collect, None);

    f176_after_a_dispatch(backend, &call).await
}

async fn f176_after_a_dispatch<B: Backend>(
    backend: &FaultyBackend<B>,
    call: &NewCall,
) -> Result<(), ConformanceError> {
    let deadline = call.deadline();
    let unicast_to_eu = dispatch_to(&group("eu"), deadline);
    let registered = registration(
        &session("eu-session"),
        NodeId::generate(),
        &group("eu"),
        std::slice::from_ref(&call.op),
    );
    backend.register(registered.clone()).await?;
    let dispatched = backend
        .dispatch(
            &call.call_id,
            broadcast_to(&["eu", "us"], Some(CollectRule::All), deadline),
        )
        .await?;
    assert!(matches!(dispatched, Transition::Applied(_)));
    let invalid = [
        ("a branch of another group", retry_branch("ap", 1, deadline)),
        (
            "a Broadcast target with a unicast branch",
            DispatchSpec {
                target: Target::Group {
                    span_id: attempt_span_id(),
                    branch: Branch::Unicast,
                    group: group("eu"),
                },
                ..unicast_to_eu
            },
        ),
    ];
    for (what, spec) in invalid {
        let rejected = backend.dispatch(&call.call_id, spec).await;
        assert!(
            matches!(rejected, Err(BackendError::Invalid { .. })),
            "{what} is invalid: {rejected:?}"
        );
    }
    assert_eq!(
        backend
            .dispatch(
                &call.call_id,
                broadcast_to(&["ap"], Some(CollectRule::All), deadline)
            )
            .await?,
        Transition::Stale,
        "a Broadcast already dispatched takes no second one"
    );
    assert_eq!(
        record_of(backend, &call.call_id).await?.branches.len(),
        2,
        "the rejected and stale dispatches added no branch"
    );
    Ok(())
}

pub async fn f177_a_collect_decision_or_dispatch_sent_again_or_raced_takes_effect_once<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start(&fixture, &["eu", "us", "ap"], quorum(2)?).await?;
    fleet.claim_all(backend, &["eu", "us", "ap"]).await?;
    fleet.finish(backend, "eu", ok_result("e")).await?;
    let first = fleet.finish(backend, "us", ok_result("u")).await?;
    let before = fleet.record(backend).await?;
    let again = fleet.finish(backend, "us", ok_result("u")).await?;
    let (
        Completion::Accepted {
            moved: first_move, ..
        },
        Completion::Accepted { is_final, moved },
    ) = (first, again)
    else {
        return Err(ConformanceError::Setup {
            what: "both sends are accepted",
        });
    };
    assert!(is_final, "the replay says the branch ended");
    assert_eq!(
        moved.made,
        Made::Replay,
        "the deciding end sent again reports a replay"
    );
    assert_eq!(first_move.made, Made::New);
    assert_eq!(
        fleet.record(backend).await?,
        before,
        "and counts nothing a second time"
    );
    assert_eq!(decided_ok_count(before.decided_outcome.as_ref()), 2);

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start(&fixture, &["eu", "us"], CollectRule::FirstOk).await?;
    fleet.claim_all(backend, &["eu", "us"]).await?;
    let answers = concurrently(vec![
        fleet.finish(backend, "eu", ok_result("e")),
        fleet.finish(backend, "us", ok_result("u")),
    ])
    .await;
    for answer in answers {
        assert!(matches!(answer?, Completion::Accepted { .. }));
    }
    let record = fleet.record(backend).await?;
    assert_eq!(
        decided_ok_count(record.decided_outcome.as_ref()),
        1,
        "two branches racing for the deciding count decide once"
    );

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start(&fixture, &["eu", "us"], CollectRule::All).await?;
    let again = backend
        .dispatch(
            &fleet.call_id(),
            broadcast_to(&["eu", "us"], Some(CollectRule::All), fleet.call.deadline()),
        )
        .await?;
    assert_eq!(
        again,
        Transition::Stale,
        "a dispatch of branches sent again is stale"
    );
    for name in ["eu", "us"] {
        let taken = backend
            .claim_invocations(claim_request(
                fleet.responder(name)?,
                &format!("once-{name}"),
                10,
            ))
            .await?;
        assert_eq!(
            taken.invocations.len(),
            1,
            "each branch was made once: {name}"
        );
    }
    Ok(())
}

pub async fn f178_a_broadcast_holds_one_slot_and_one_dedup_record_until_the_call_ends<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for rule in [CollectRule::All, CollectRule::FirstOk] {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let mut call = as_broadcast(keyed_with(
            &alerts(),
            conformance_start(),
            ("scope", "key"),
            "request",
            TERMS,
        ));
        call.quotas = vec![slots("per-tenant", "acme", 1)];
        let fleet = start_call(&fixture, call, &["eu", "us"], rule).await?;
        fleet.claim_all(backend, &["eu", "us"]).await?;
        let throttled_now = throttled("per-tenant", Duration::ZERO);

        assert_eq!(
            admit_under(backend, vec![slots("per-tenant", "acme", 1)])
                .await?
                .1,
            throttled_now,
            "{rule:?}: the Broadcast holds one slot while its branches run"
        );
        fleet.finish(backend, "eu", ok_result("e")).await?;
        assert_eq!(
            admit_under(backend, vec![slots("per-tenant", "acme", 1)])
                .await?
                .1,
            throttled_now,
            "{rule:?}: a branch ending, even deciding the call, does not free the slot"
        );
        assert_eq!(
            record(backend, &alerts())
                .await
                .ok()
                .flatten()
                .map(|r| r.state),
            None,
            "the sample key is another op's"
        );
        let state = backend
            .dedup_record(&alerts(), "scope", "key")
            .await?
            .map(|record| record.state);
        assert_eq!(
            state,
            Some(DedupRecordState::InFlight),
            "{rule:?}: the Dedup Record stays in flight until the last branch ends"
        );
        let last = if rule == CollectRule::All {
            ok_result("u")
        } else {
            AttemptResult::Cancelled
        };
        fleet.finish(backend, "us", last).await?;
        assert!(
            matches!(
                admit_under(backend, vec![slots("per-tenant", "acme", 1)])
                    .await?
                    .1,
                Admission::Admitted { .. }
            ),
            "{rule:?}: the slot is free once the call ended"
        );
        assert!(
            matches!(
                backend
                    .dedup_record(&alerts(), "scope", "key")
                    .await?
                    .map(|record| record.state),
                Some(DedupRecordState::Completed { .. })
            ),
            "{rule:?}: the record completes with the call"
        );
    }

    f178_a_cancelled_broadcast_releases_its_record(factory).await
}

async fn f178_a_cancelled_broadcast_releases_its_record<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = as_broadcast(keyed_with(
        &alerts(),
        conformance_start(),
        ("scope", "key"),
        "request",
        TERMS,
    ));
    let fleet = start_call(&fixture, call, &["eu"], CollectRule::All).await?;
    fleet.claim(backend, "eu", "first").await?;
    backend
        .cancel(by_id(fleet.call_id()), cancel_request())
        .await?;
    assert!(
        backend
            .dedup_record(&alerts(), "scope", "key")
            .await?
            .is_some(),
        "a cancelled Broadcast keeps its record while a branch stops"
    );
    fleet
        .finish(backend, "eu", AttemptResult::Cancelled)
        .await?;
    assert_eq!(
        backend.dedup_record(&alerts(), "scope", "key").await?,
        None,
        "and releases it when the last branch ends"
    );
    Ok(())
}

pub async fn f179_a_broadcast_caches_the_decided_results_together_against_the_size_limit<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for (rule, first, second, cached) in [
        (CollectRule::All, "12345", "12345", false),
        (CollectRule::All, "1234", "1234", true),
        (CollectRule::FirstOk, "12345", "12345", true),
    ] {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let call = as_broadcast(keyed_with(
            &alerts(),
            conformance_start(),
            ("scope", "key"),
            "request",
            TERMS,
        ));
        let fleet = start_call(&fixture, call, &["eu", "us"], rule).await?;
        fleet.claim_all(backend, &["eu", "us"]).await?;
        fleet.finish(backend, "eu", ok_result(first)).await?;
        fleet.finish(backend, "us", ok_result(second)).await?;
        let record = backend.dedup_record(&alerts(), "scope", "key").await?;
        assert_eq!(
            record.map(|record| record.state),
            Some(DedupRecordState::Completed { cached }),
            "{rule:?} {first:?} {second:?}: the results of the decided snapshot count together against the limit of {} bytes",
            TERMS.max_cached_result_bytes
        );
        assert!(
            backend.result(&fleet.call_id()).await?.is_some(),
            "the call keeps its result either way"
        );
    }
    Ok(())
}

const WAIT: Duration = Duration::from_secs(10);

/// A Broadcast call admitted and waiting for responders until `WAIT` from now.
async fn waiting_broadcast<B: Backend>(
    backend: &FaultyBackend<B>,
) -> Result<NewCall, ConformanceError> {
    let call = broadcast_call(conformance_start());
    backend.admit(call.clone()).await?;
    backend
        .wait_one(&call.call_id, later(conformance_start(), WAIT), None)
        .await?;
    Ok(call)
}

pub async fn f83_a_broadcast_waits_backend_driven_and_a_reaper_dispatches_it_when_members_appear<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = waiting_broadcast(backend).await?;
    let id = call.call_id;
    let record = record_of(backend, &id).await?;
    assert_eq!(
        (
            record.state,
            record.wait_until,
            record
                .branches
                .iter()
                .map(|branch| (branch.branch.clone(), branch.state))
                .collect::<Vec<_>>()
        ),
        (
            CallState::Waiting,
            Some(later(conformance_start(), WAIT)),
            vec![(Branch::Unicast, CallState::Waiting)]
        ),
        "a Broadcast waits as a call does, as the one branch it is until its dispatch"
    );

    fixture.clock().set(later(conformance_start(), WAIT))?;
    assert_eq!(
        claimed_of(backend, ExpiryKind::Wait).await?,
        vec![(ExpiryKind::Wait, ExpirySubject::Call(id))],
        "its Wait entry is due at the end of the wait"
    );
    let Transition::Applied(moved) = backend
        .dispatch(
            &id,
            broadcast_to(&["eu", "us"], Some(CollectRule::All), call.deadline()),
        )
        .await?
    else {
        return Err(ConformanceError::Setup {
            what: "a reaper dispatches the waiting Broadcast",
        });
    };
    assert_eq!(
        moved.call,
        call_moved(CallState::Waiting, CallState::Queued, None)
    );
    assert_eq!(
        record_of(backend, &id).await?.branches.len(),
        2,
        "the members that appeared are its branches"
    );
    fixture.clock().set(later(conformance_start(), 2 * WAIT))?;
    assert_eq!(
        claimed_of(backend, ExpiryKind::Wait).await?,
        Vec::new(),
        "and dispatching removed the Wait entry"
    );
    Ok(())
}

pub async fn f92_a_waiting_broadcast_is_rescheduled_from_waiting_to_waiting_and_ends_without_responders<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = waiting_broadcast(backend).await?;
    let id = call.call_id;
    let until = later(conformance_start(), WAIT);
    let recheck = later(conformance_start(), 2 * SECOND);

    let Transition::Applied(moved) = backend.wait_one(&id, until, Some(recheck)).await? else {
        return Err(ConformanceError::Setup {
            what: "a waiting Broadcast is rescheduled",
        });
    };
    assert_eq!(moved.made, Made::New);
    assert_eq!(
        moved.call,
        call_moved(CallState::Waiting, CallState::Waiting, None)
    );
    assert_eq!(
        backend.wait_one(&id, until, Some(recheck)).await?,
        Transition::Applied(Moved {
            made: Made::Replay,
            call: call_moved(CallState::Waiting, CallState::Waiting, None),
            attempts: Vec::new()
        }),
        "the same wait sent again is a replay"
    );
    fixture.clock().set(recheck)?;
    assert_eq!(
        claimed_of(backend, ExpiryKind::Wait).await?,
        vec![(ExpiryKind::Wait, ExpirySubject::Call(id))],
        "its entry is due at the re-check"
    );

    fixture.clock().set(until)?;
    let Transition::Applied(moved) = backend
        .resolve(super::retrying::wait_expired(id, Next::Final))
        .await?
    else {
        return Err(ConformanceError::Setup {
            what: "the wait of a Broadcast expires",
        });
    };
    assert_eq!(
        moved.call,
        call_moved(
            CallState::Waiting,
            CallState::Completed,
            Some(of_branch(id, OutcomeCode::NoResponders, Executed::No, 0))
        ),
        "no group after the wait ends the call NO_RESPONDERS with no branch"
    );
    Ok(())
}

pub async fn f180_a_branch_still_running_when_the_collect_is_decided_is_decided_as_unknown_with_its_attempt<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let queue_until = later(conformance_start(), Duration::from_secs(2));
    let fleet = start_call_until(
        &fixture,
        broadcast_call(backend.now().await?),
        &["eu", "us", "ap"],
        quorum(2)?,
        queue_until,
    )
    .await?;
    let id = fleet.call_id();
    fleet.claim(backend, "ap", "first").await?;
    fixture.clock().set(queue_until)?;
    for name in ["eu", "us"] {
        let ended = backend
            .resolve(queue_expired(
                &AttemptRef {
                    call_id: id,
                    branch: branch_of_group(name),
                    attempt: number(1),
                },
                OutcomeCode::NoResponders,
                Next::Final,
            ))
            .await?;
        assert!(matches!(ended, Transition::Applied(_)), "{ended:?}");
    }

    let record = fleet.record(backend).await?;
    let no_responders = |name: &str| {
        result_of(
            name,
            of_branch(id, OutcomeCode::NoResponders, Executed::No, 1),
            "",
        )
    };
    assert_eq!(
        record.decided_outcome,
        snapshot(
            of_branch(id, OutcomeCode::Incomplete, Executed::Unknown, 3),
            vec![
                no_responders("eu"),
                no_responders("us"),
                result_of("ap", collect_cancelled(id, Executed::Unknown, 1), ""),
            ]
        ),
        "the running branch is decided CANCELLED/COLLECT_SATISFIED, executed UNKNOWN with its attempt, and so is the call"
    );
    assert_eq!(record.outcome, None, "the running branch is still stopping");
    Ok(())
}

async fn keyed_record_state<B: Backend>(
    backend: &FaultyBackend<B>,
) -> Result<Option<DedupRecordState>, ConformanceError> {
    Ok(backend
        .dedup_record(&alerts(), "scope", "key")
        .await?
        .map(|record| record.state))
}

pub async fn f181_an_incomplete_broadcast_completes_its_dedup_record_when_its_last_branch_ends<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let keyed = || {
        as_broadcast(keyed_with(
            &alerts(),
            conformance_start(),
            ("scope", "key"),
            "request",
            TERMS,
        ))
    };
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start_call(&fixture, keyed(), &["eu", "us"], CollectRule::All).await?;
    fleet.claim_all(backend, &["eu", "us"]).await?;
    fleet.finish(backend, "eu", ok_result("e")).await?;
    fleet.finish(backend, "us", app_error(false)).await?;
    assert_eq!(
        fleet.record(backend).await?.outcome.map(|o| o.code()),
        Some(OutcomeCode::Incomplete)
    );
    assert_eq!(
        keyed_record_state(backend).await?,
        Some(DedupRecordState::Completed { cached: false }),
        "INCOMPLETE by count (its results are over the limit of the sample policy) keeps the record, so the same key does not run the handlers again"
    );

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start_call(&fixture, keyed(), &["eu", "us"], CollectRule::All).await?;
    fleet.claim_all(backend, &["eu", "us"]).await?;
    fixture
        .clock()
        .set(fleet.call.test_time_at(fleet.call.deadline()))?;
    backend.resolve(deadline_of(fleet.call_id())).await?;
    assert_eq!(
        keyed_record_state(backend).await?,
        Some(DedupRecordState::InFlight),
        "a branch is still stopping"
    );
    for name in ["eu", "us"] {
        fleet
            .finish(backend, name, AttemptResult::Cancelled)
            .await?;
    }
    assert_eq!(
        fleet.record(backend).await?.outcome.map(|o| o.code()),
        Some(OutcomeCode::Incomplete)
    );
    assert_eq!(
        keyed_record_state(backend).await?,
        Some(DedupRecordState::Completed { cached: true }),
        "INCOMPLETE at the deadline keeps the record once the last branch ends"
    );
    Ok(())
}

/// A keyed Broadcast and a plain one, admitted and not dispatched.
async fn undispatched<B: Backend>(
    backend: &FaultyBackend<B>,
    keyed: bool,
) -> Result<NewCall, ConformanceError> {
    let at = backend.now().await?;
    let call = if keyed {
        as_broadcast(keyed_with(
            &alerts(),
            at,
            ("scope", "key"),
            "request",
            TERMS,
        ))
    } else {
        broadcast_call(at)
    };
    backend.admit(call.clone()).await?;
    Ok(call)
}

/// The call ended `INCOMPLETE`, executed `NO`, with no attempt and no branch.
async fn assert_incomplete_with_no_branch<B: Backend>(
    backend: &FaultyBackend<B>,
    call: &NewCall,
    moved: &CallMove,
) -> Result<(), ConformanceError> {
    let incomplete = of_branch(call.call_id, OutcomeCode::Incomplete, Executed::No, 0);
    assert_eq!(
        *moved,
        call_moved(
            CallState::Admitted,
            CallState::Completed,
            Some(incomplete.clone())
        )
    );
    let record = backend
        .call(&call.call_id)
        .await?
        .ok_or(ConformanceError::Setup {
            what: "the ended Broadcast has a record",
        })?;
    assert_eq!(
        (
            record.state,
            record.outcome,
            record
                .branches
                .iter()
                .map(|head| (head.branch.clone(), head.outcome.clone()))
                .collect::<Vec<_>>()
        ),
        (
            CallState::Completed,
            Some(incomplete.clone()),
            vec![(Branch::Unicast, Some(incomplete))]
        ),
        "no branch of a group was made for a result that cannot count: only the call's own head is listed"
    );
    Ok(())
}

pub async fn f223_a_broadcast_failed_incomplete_before_its_dispatch_ends_incomplete_with_no_branch_and_keeps_its_key<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for keyed in [false, true] {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let call = undispatched(backend, keyed).await?;
        let failed = of_unclaimed(
            fail(OutcomeCode::Incomplete, ""),
            call.call_id,
            1,
            Next::Final,
        );

        let Transition::Applied(moved) = backend.resolve(failed.clone()).await? else {
            return Err(ConformanceError::Setup {
                what: "an undispatched Broadcast is failed INCOMPLETE",
            });
        };

        assert_incomplete_with_no_branch(backend, &call, &moved.call).await?;
        assert_eq!(
            backend.resolve(failed).await?,
            Transition::Stale,
            "the failure applies once"
        );
        assert_eq!(
            keyed_record_state(backend).await?,
            keyed.then_some(DedupRecordState::Completed { cached: true }),
            "a key's record is kept as the one of a Broadcast whose deadline came before its dispatch"
        );
    }
    Ok(())
}

pub async fn f224_a_broadcast_whose_deadline_comes_before_its_dispatch_ends_incomplete_with_no_branch<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for keyed in [false, true] {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let call = undispatched(backend, keyed).await?;
        fixture.clock().set(call.test_time_at(call.deadline()))?;

        let Transition::Applied(moved) = backend.resolve(deadline_of(call.call_id)).await? else {
            return Err(ConformanceError::Setup {
                what: "the deadline applies to an undispatched Broadcast",
            });
        };

        assert_incomplete_with_no_branch(backend, &call, &moved.call).await?;
        assert_eq!(
            backend.resolve(deadline_of(call.call_id)).await?,
            Transition::Stale,
            "the deadline applies once"
        );
        assert_eq!(
            keyed_record_state(backend).await?,
            keyed.then_some(DedupRecordState::Completed { cached: true }),
            "a bare INCOMPLETE keeps the record of its key"
        );
    }
    Ok(())
}

/// A Broadcast to one group, collected by all, whose deadline is twenty seconds after the start and whose only
/// branch a timer stopped at five seconds with `pending`: the clock stands at the timer's instant.
async fn timed_out_branch<B: Backend>(
    fixture: &ConformanceFixture<B>,
    reason: ResolveReason,
    pending: &Outcome,
) -> Result<Fleet, ConformanceError> {
    let backend = fixture.backend();
    let mut call = broadcast_call(backend.now().await?);
    call.timeout = Duration::from_secs(20);
    if let Some(policy) = call.record.policy.as_mut() {
        policy.attempt_timeout_ms = Some(5_000);
        policy.progress_interval_ms = Some(5_000);
    }
    let fleet = start_call(fixture, call, &["eu"], CollectRule::All).await?;
    fleet.claim(backend, "eu", "first").await?;
    fixture
        .clock()
        .set(later(conformance_start(), Duration::from_secs(5)))?;
    backend
        .resolve(of_attempt(
            reason,
            &fleet.attempt("eu", 1),
            Next::Stop {
                pending_outcome: pending.clone(),
            },
        ))
        .await?;
    Ok(fleet)
}

/// What the decided snapshot of the call lists for its only branch, and the code of the decided outcome.
async fn decided_of_the_only_branch<B: Backend>(
    backend: &FaultyBackend<B>,
    fleet: &Fleet,
) -> Result<(OutcomeCode, Vec<BranchResult>), ConformanceError> {
    let record = fleet.record(backend).await?;
    let decided = record.decided_outcome.ok_or(ConformanceError::Setup {
        what: "the Broadcast is decided",
    })?;
    Ok((decided.outcome.code(), decided.branches))
}

pub async fn f228_the_deadline_makes_the_branch_of_a_broadcast_a_timer_stopped_deadline_exceeded<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for (timer, reason, pending) in timers() {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let fleet = timed_out_branch(&fixture, reason, &pending).await?;
        let id = fleet.call_id();
        fixture.clock().set(fleet.call.deadline())?;

        backend.resolve(deadline_of(id)).await?;

        assert_eq!(
            decided_of_the_only_branch(backend, &fleet).await?,
            (
                OutcomeCode::Incomplete,
                vec![result_of(
                    "eu",
                    of_branch(id, OutcomeCode::DeadlineExceeded, Executed::Unknown, 1),
                    ""
                )]
            ),
            "the deadline replaces the pending outcome of {timer} on the branch, as it does a unicast call's"
        );
    }
    Ok(())
}

pub async fn f229_a_cancel_before_the_deadline_replaces_the_pending_outcome_a_timer_set_on_a_branch<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for (timer, reason, pending) in timers() {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let fleet = timed_out_branch(&fixture, reason, &pending).await?;
        let id = fleet.call_id();
        fixture
            .clock()
            .set(earlier(fleet.call.deadline(), Duration::from_micros(1)))?;

        backend.cancel(by_id(id), cancel_request()).await?;

        assert_eq!(
            decided_of_the_only_branch(backend, &fleet).await?,
            (
                OutcomeCode::Cancelled,
                vec![result_of(
                    "eu",
                    of_branch(id, OutcomeCode::Cancelled, Executed::Unknown, 1),
                    ""
                )]
            ),
            "a cancel one microsecond before the deadline replaces the pending outcome of {timer} on the branch"
        );
    }
    Ok(())
}

pub async fn f230_a_cancel_at_or_after_the_deadline_leaves_a_branch_a_timer_stopped_deadline_exceeded<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for (timer, reason, pending) in timers() {
        for after_the_deadline in [false, true] {
            let fixture = ConformanceFixture::new(factory).await?;
            let backend = fixture.backend();
            let fleet = timed_out_branch(&fixture, reason.clone(), &pending).await?;
            let id = fleet.call_id();
            fixture.clock().set(fleet.call.deadline())?;
            if after_the_deadline {
                fixture.clock().advance(SECOND)?;
            }

            backend.cancel(by_id(id), cancel_request()).await?;

            assert_eq!(
                decided_of_the_only_branch(backend, &fleet).await?,
                (
                    OutcomeCode::Cancelled,
                    vec![result_of(
                        "eu",
                        of_branch(id, OutcomeCode::DeadlineExceeded, Executed::Unknown, 1),
                        ""
                    )]
                ),
                "a cancel {} replaces nothing of the pending outcome of {timer} on the branch: the deadline's stands",
                if after_the_deadline {
                    "after the deadline"
                } else {
                    "at the deadline instant"
                }
            );
        }
    }
    Ok(())
}

pub async fn f231_a_waiting_broadcast_failed_incomplete_ends_at_once_where_any_other_failure_waits_for_the_end_of_the_wait<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let wait_until = later(conformance_start(), WAIT);
    for at in [
        conformance_start(),
        earlier(wait_until, Duration::from_micros(1)),
    ] {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let call = waiting_broadcast(backend).await?;
        fixture.clock().set(at)?;
        let before = record_of(backend, &call.call_id).await?;

        assert_eq!(
            backend
                .resolve(of_unclaimed(
                    fail(OutcomeCode::NoResponders, ""),
                    call.call_id,
                    1,
                    Next::Final
                ))
                .await?,
            Transition::Stale,
            "a failure that is not INCOMPLETE would end the wait early"
        );
        assert_eq!(record_of(backend, &call.call_id).await?, before);

        let failed = of_unclaimed(
            fail(OutcomeCode::Incomplete, ""),
            call.call_id,
            1,
            Next::Final,
        );
        let Transition::Applied(moved) = backend.resolve(failed.clone()).await? else {
            return Err(ConformanceError::Setup {
                what: "a waiting Broadcast is failed INCOMPLETE",
            });
        };
        let incomplete = of_branch(call.call_id, OutcomeCode::Incomplete, Executed::No, 0);
        assert_eq!(
            moved.call,
            call_moved(
                CallState::Waiting,
                CallState::Completed,
                Some(incomplete.clone())
            ),
            "a quorum the live groups cannot reach ends the Broadcast while it waits, at {at:?}"
        );
        let record = record_of(backend, &call.call_id).await?;
        assert_eq!(
            (record.state, record.outcome),
            (CallState::Completed, Some(incomplete))
        );
        assert_eq!(
            backend.resolve(failed).await?,
            Transition::Stale,
            "the failure applies once"
        );
        fixture.clock().set(wait_until)?;
        assert_eq!(
            backend
                .claim_expired(
                    ClaimId::generate(),
                    ExpiryKind::Wait,
                    10,
                    Duration::from_secs(30)
                )
                .await?,
            Vec::new(),
            "the ended call has no Wait entry left"
        );
    }
    Ok(())
}
