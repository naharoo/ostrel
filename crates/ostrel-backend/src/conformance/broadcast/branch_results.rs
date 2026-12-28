//! The results of a Broadcast's branches as they stand while the call runs: the branches that ended, with the
//! response of each `OK`, in the order of the dispatch, until the decision fixes the snapshot `Final` carries.

use crate::conformance::samples::SampleDeadline as _;
use crate::conformance::samples::redelivery_until;
use std::collections::BTreeSet;
use std::time::Duration;

use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{BranchResult, Executed, Outcome, OutcomeCode};
use ostrel_values::NodeId;

use super::super::cancellation::{of_attempt, timers};
use super::super::dedup::{TERMS, keyed_with};
use super::super::events::next_event;
use super::super::retrying::{
    BACKOFF, by_id, cancel_request, claim_one, deadline_of, fail, number, queue_expired, timed_out,
};
use super::super::samples::{
    ATTEMPT_LEASE_TTL, RESULT_RETENTION, claim_request, dispatch_to, earlier, group, later,
    new_call, op, registration, session,
};
use super::super::scenarios::{app_error, ok_result};
use super::{
    Fleet, alerts, as_broadcast, branch, branch_of_group, broadcast_call, collect_cancelled,
    of_branch, result_of, retry_branch, start, start_call, start_call_until,
};
use crate::conformance::{BackendFactory, ConformanceError, ConformanceFixture, conformance_start};
use crate::types::{
    AttemptResult, CallState, Channel, CollectRule, DedupRecordState, Event, Next, Resolve,
    ResolveReason, ResolveTarget, Transition,
};
use crate::{Backend, BackendError};

async fn read<B: Backend>(
    backend: &B,
    call_id: &CallId,
) -> Result<Option<Vec<BranchResult>>, BackendError> {
    read_excluding(backend, call_id, &[]).await
}

async fn read_excluding<B: Backend>(
    backend: &B,
    call_id: &CallId,
    excluded: &[&str],
) -> Result<Option<Vec<BranchResult>>, BackendError> {
    let excluded: BTreeSet<String> = excluded.iter().map(|group| (*group).to_owned()).collect();
    backend.branch_results(call_id, &excluded).await
}

fn ended(fleet_id: CallId, name: &str, payload: &str) -> BranchResult {
    result_of(
        name,
        of_branch(fleet_id, OutcomeCode::Ok, Executed::Yes, 1),
        payload,
    )
}

const SECOND: Duration = Duration::from_secs(1);
const ONE_MICROSECOND: Duration = Duration::from_micros(1);

fn ended_by(call_id: CallId, name: &str, payload: &str, attempts: u32) -> BranchResult {
    result_of(
        name,
        of_branch(call_id, OutcomeCode::Ok, Executed::Yes, attempts),
        payload,
    )
}

pub async fn f232_the_results_of_the_branches_that_ended_are_readable_while_the_broadcast_runs_in_the_order_of_the_dispatch<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start(&fixture, &["eu", "us", "ap"], CollectRule::All).await?;
    let id = fleet.call_id();
    assert_eq!(
        read(backend, &id).await?,
        Some(Vec::new()),
        "a Broadcast whose branches are all queued has no ended branch"
    );
    fleet.claim_all(backend, &["eu", "ap"]).await?;
    assert_eq!(
        read(backend, &id).await?,
        Some(Vec::new()),
        "a branch that runs, and one that waits in its queue, are not ended"
    );

    fleet.finish(backend, "ap", ok_result("a")).await?;
    assert_eq!(
        read(backend, &id).await?,
        Some(vec![ended(id, "ap", "a")]),
        "the branch that ended is read with its group, its outcome and its response"
    );

    fleet.finish(backend, "eu", app_error(false)).await?;
    let record = fleet.record(backend).await?;
    let failed = branch(&record, "eu")?.outcome.clone();
    assert_eq!(
        read(backend, &id).await?,
        Some(vec![
            BranchResult {
                group: "eu".to_owned(),
                outcome: failed,
                payload: Vec::new(),
            },
            ended(id, "ap", "a"),
        ]),
        "the ended branches come in the order of the dispatch, whatever the order of their ends; a branch that \
         did not answer carries no response, and the branch still queued is not read"
    );
    assert_eq!(
        record.decided_outcome, None,
        "the Broadcast is still undecided, so the read is of branches as they end"
    );
    f232_a_stopping_branch_is_read_once_its_attempt_ended(factory).await
}

async fn f232_a_stopping_branch_is_read_once_its_attempt_ended<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut call = broadcast_call(conformance_start());
    if let Some(policy) = call.record.policy.as_mut() {
        policy.attempt_timeout_ms = Some(5_000);
        policy.progress_interval_ms = Some(5_000);
    }
    let fleet = start_call(&fixture, call, &["eu", "us"], CollectRule::All).await?;
    let id = fleet.call_id();
    fleet.claim_all(backend, &["eu", "us"]).await?;
    fixture
        .clock()
        .set(later(conformance_start(), 5 * SECOND))?;
    let [(_, reason, pending), _] = timers();
    backend
        .resolve(of_attempt(
            reason,
            &fleet.attempt("eu", 1),
            Next::Stop {
                pending_outcome: pending,
            },
        ))
        .await?;
    let record = fleet.record(backend).await?;
    assert_eq!(
        record.decided_outcome, None,
        "a timer stopping one branch does not decide the Broadcast"
    );
    assert_eq!(
        read(backend, &id).await?,
        Some(Vec::new()),
        "a branch whose attempt is still stopping, with its outcome pending, has not ended"
    );

    fleet
        .finish(backend, "eu", AttemptResult::Cancelled)
        .await?;
    let outcome = branch(&fleet.record(backend).await?, "eu")?.outcome.clone();
    assert_eq!(
        outcome
            .as_ref()
            .map(|outcome| (outcome.code(), outcome.detail_code.as_str())),
        Some((OutcomeCode::DeadlineExceeded, "ATTEMPT_TIMEOUT")),
        "the branch ended with the outcome the timer set"
    );
    assert_eq!(
        read(backend, &id).await?,
        Some(vec![BranchResult {
            group: "eu".to_owned(),
            outcome,
            payload: Vec::new(),
        }]),
        "once its attempt ended the branch is read, once"
    );
    Ok(())
}

pub async fn f233_a_branch_that_retried_is_read_once_with_its_final_outcome_and_not_while_it_backs_off<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start(&fixture, &["eu", "us"], CollectRule::All).await?;
    let id = fleet.call_id();
    fleet.claim_all(backend, &["eu", "us"]).await?;
    let retry_at = later(conformance_start(), BACKOFF);
    backend
        .complete(
            &fleet.attempt("eu", 1),
            app_error(true),
            Next::RetryAt(retry_at),
        )
        .await?;
    assert_eq!(
        read(backend, &id).await?,
        Some(Vec::new()),
        "a branch whose attempt ended and backs off for a retry has not ended"
    );

    fixture.clock().set(retry_at)?;
    backend
        .dispatch(&id, retry_branch("eu", 2, fleet.call.deadline()))
        .await?;
    claim_one(
        backend,
        fleet.responder("eu")?,
        "eu-second",
        ATTEMPT_LEASE_TTL,
    )
    .await?;
    assert_eq!(
        read(backend, &id).await?,
        Some(Vec::new()),
        "nor has a branch whose retry runs"
    );

    backend
        .complete(&fleet.attempt("eu", 2), ok_result("again"), Next::Final)
        .await?;
    let record = fleet.record(backend).await?;
    let outcome = branch(&record, "eu")?.outcome.clone();
    assert_eq!(
        outcome,
        Some(of_branch(id, OutcomeCode::Ok, Executed::Yes, 2)),
        "the branch ended with its second attempt"
    );
    assert_eq!(
        read(backend, &id).await?,
        Some(vec![BranchResult {
            group: "eu".to_owned(),
            outcome,
            payload: b"again".to_vec(),
        }]),
        "the branch that retried is read once, with its final outcome and the response of its winning attempt"
    );
    f233_a_late_result_of_an_older_attempt_that_wins_is_the_response_read(factory).await?;
    f233_a_redelivered_branch_is_not_read_while_it_is_queued_again(factory).await
}

async fn f233_a_late_result_of_an_older_attempt_that_wins_is_the_response_read<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let retry_at = later(conformance_start(), 20 * SECOND);
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut call = broadcast_call(conformance_start());
    if let Some(policy) = call.record.policy.as_mut() {
        policy.attempt_timeout_ms = Some(10_000);
    }
    let fleet = start_call(&fixture, call, &["eu", "us"], CollectRule::All).await?;
    let id = fleet.call_id();
    fleet.claim_all(backend, &["eu", "us"]).await?;
    fixture
        .clock()
        .set(later(conformance_start(), 10 * SECOND))?;
    backend
        .resolve(timed_out(
            &fleet.attempt("eu", 1),
            Next::StopAndRetryAt(retry_at),
        ))
        .await?;
    assert_eq!(
        read(backend, &id).await?,
        Some(Vec::new()),
        "a branch whose attempt was stopped for a retry has not ended"
    );

    fleet.finish(backend, "eu", ok_result("late")).await?;
    let outcome = branch(&fleet.record(backend).await?, "eu")?.outcome.clone();
    assert_eq!(
        outcome
            .as_ref()
            .map(|outcome| (outcome.code(), outcome.attempts)),
        Some((OutcomeCode::Ok, 1)),
        "the older attempt's OK won the branch"
    );
    assert_eq!(
        read(backend, &id).await?,
        Some(vec![BranchResult {
            group: "eu".to_owned(),
            outcome,
            payload: b"late".to_vec(),
        }]),
        "the response read is the winner's, though a retry was waiting"
    );
    Ok(())
}

async fn f233_a_redelivered_branch_is_not_read_while_it_is_queued_again<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start(&fixture, &["eu", "us"], CollectRule::All).await?;
    let id = fleet.call_id();
    fleet.claim_all(backend, &["eu", "us"]).await?;
    backend
        .complete(
            &fleet.attempt("us", 1),
            app_error(true),
            redelivery_until(fleet.call.deadline()),
        )
        .await?;
    assert_eq!(
        read(backend, &id).await?,
        Some(Vec::new()),
        "a branch queued again for a redelivery has not ended"
    );

    claim_one(
        backend,
        fleet.responder("us")?,
        "us-second",
        ATTEMPT_LEASE_TTL,
    )
    .await?;
    backend
        .complete(
            &fleet.attempt("us", 2),
            ok_result("redelivered"),
            Next::Final,
        )
        .await?;
    assert_eq!(
        read(backend, &id).await?,
        Some(vec![ended_by(id, "us", "redelivered", 2)]),
        "the redelivered branch is read once, with the attempt that won"
    );
    Ok(())
}

pub async fn f234_once_the_collect_is_decided_the_read_is_the_decided_snapshot_which_a_late_result_does_not_change<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start(&fixture, &["eu", "us", "ap"], CollectRule::FirstOk).await?;
    let id = fleet.call_id();
    fleet.claim_all(backend, &["eu", "us"]).await?;
    fleet.finish(backend, "eu", ok_result("e")).await?;

    let record = fleet.record(backend).await?;
    let decided = record
        .decided_outcome
        .clone()
        .ok_or(ConformanceError::Setup {
            what: "the first OK decides a FIRST_OK Broadcast",
        })?;
    let read_now = read(backend, &id).await?.unwrap_or_default();
    assert_eq!(
        read_now, decided.branches,
        "after the decision the read is the snapshot the decision fixed, with every branch"
    );
    assert_eq!(
        read_now.first(),
        Some(&ended(id, "eu", "e")),
        "the winning branch, with its response"
    );
    assert_eq!(
        read_now.get(1),
        Some(&result_of(
            "us",
            collect_cancelled(id, Executed::Unknown, 1),
            ""
        )),
        "the branch that was running is read as the outcome it takes when its attempt ends"
    );
    assert_eq!(
        read_now
            .get(2)
            .and_then(|result| result.outcome.as_ref())
            .map(|outcome| outcome.detail_code.clone()),
        Some("COLLECT_SATISFIED".to_owned()),
        "the branch cancelled by the collect before it was claimed is read CANCELLED/COLLECT_SATISFIED"
    );

    fleet.finish(backend, "us", ok_result("late")).await?;
    assert_eq!(
        read(backend, &id).await?,
        Some(decided.branches.clone()),
        "a result that arrives after the decision is not in the snapshot"
    );
    let completed = backend.result(&id).await?;
    assert_eq!(
        completed.map(|stored| stored.branches),
        Some(decided.branches),
        "and after completion the read still agrees with what Final carries"
    );
    Ok(())
}

pub async fn f235_a_call_that_is_not_a_dispatched_broadcast_has_no_ended_branch_and_an_unknown_call_has_no_record<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    assert_eq!(
        read(backend, &CallId::generate()).await?,
        None,
        "an unknown call has no record to read"
    );

    let head = broadcast_call(conformance_start());
    backend.admit(head.clone()).await?;
    assert_eq!(
        read(backend, &head.call_id).await?,
        Some(Vec::new()),
        "a Broadcast not dispatched yet has no branch"
    );

    let unicast = new_call(&op("acme.orders.v1.Orders/Create"), conformance_start());
    let responder = registration(
        &session("unicast-session"),
        NodeId::generate(),
        &group("eu"),
        std::slice::from_ref(&unicast.op),
    );
    backend.register(responder.clone()).await?;
    backend.admit(unicast.clone()).await?;
    backend
        .dispatch(
            &unicast.call_id,
            dispatch_to(&group("eu"), unicast.deadline()),
        )
        .await?;
    let claimed = backend
        .claim_invocations(claim_request(&responder, "unicast-claim", 1))
        .await?;
    let attempt = claimed
        .invocations
        .first()
        .map(|invocation| invocation.attempt_ref.clone())
        .ok_or(ConformanceError::Setup {
            what: "the responder claims the unicast call",
        })?;
    assert_eq!(
        read(backend, &unicast.call_id).await?,
        Some(Vec::new()),
        "a unicast call that runs has no branch to report"
    );
    backend
        .complete(&attempt, ok_result("done"), Next::Final)
        .await?;
    assert_eq!(
        read(backend, &unicast.call_id).await?,
        Some(Vec::new()),
        "nor has a unicast call that ended: its response is its result's"
    );
    f235_an_expired_call_has_no_record(factory).await
}

async fn f235_an_expired_call_has_no_record<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start(&fixture, &["eu"], CollectRule::All).await?;
    let id = fleet.call_id();
    fleet.claim_all(backend, &["eu"]).await?;
    fleet.finish(backend, "eu", ok_result("a")).await?;
    let expires_at = later(conformance_start(), RESULT_RETENTION);

    fixture.clock().set(earlier(expires_at, ONE_MICROSECOND))?;
    assert_eq!(
        read(backend, &id).await?,
        Some(vec![ended(id, "eu", "a")]),
        "a completed Broadcast is read until its result retention ends"
    );
    fixture.clock().set(expires_at)?;
    assert_eq!(
        read(backend, &id).await?,
        None,
        "a call that expired has no record to read"
    );
    Ok(())
}

pub async fn f236_a_response_over_the_cached_result_limit_is_read_whole_and_a_branch_end_announces_itself_on_the_call_channel<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let limit = usize::try_from(TERMS.max_cached_result_bytes).map_err(
        |_too_large: std::num::TryFromIntError| ConformanceError::Setup {
            what: "the cache limit of the terms fits in memory",
        },
    )?;
    for length in [limit, limit + 1] {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let call = as_broadcast(keyed_with(
            &alerts(),
            conformance_start(),
            ("scope", "key"),
            "request",
            TERMS,
        ));
        let fleet: Fleet = start_call(&fixture, call, &["eu", "us"], CollectRule::All).await?;
        let id = fleet.call_id();
        fleet.claim_all(backend, &["eu", "us"]).await?;
        let mut events = backend.subscribe(&[Channel::Call(id)]).await?;

        let payload = "x".repeat(length);
        fleet.finish(backend, "eu", ok_result(&payload)).await?;
        assert_eq!(
            read(backend, &id).await?,
            Some(vec![ended(id, "eu", &payload)]),
            "a response of {length} bytes is read whole, whatever the limit of {limit} bytes caches"
        );
        assert_eq!(
            next_event(&mut events).await?,
            Event::CallChanged {
                call_id: id,
                state: CallState::Running,
            },
            "the end of a branch that leaves the call running announces the call's change"
        );
        fleet.finish(backend, "us", ok_result(&payload)).await?;
        assert_eq!(
            next_event(&mut events).await?,
            Event::CallChanged {
                call_id: id,
                state: CallState::Completed,
            },
            "the end of the second branch is announced as the call's completion, and the first end was announced once"
        );
        nothing_follows(backend, &mut events, id, "the end of the second branch").await?;
        let record = backend.dedup_record(&alerts(), "scope", "key").await?;
        assert_eq!(
            record.map(|record| record.state),
            Some(DedupRecordState::Completed { cached: false }),
            "the results together are over the limit, so the Dedup Record does not cache them"
        );
        assert_eq!(
            read(backend, &id).await?.map(|results| results.len()),
            Some(2),
            "yet the call keeps the results of its branches"
        );
    }
    f236_every_other_way_a_branch_ends_announces_it(factory).await
}

/// What a branch end of each kind the call stays `RUNNING` through reads as: the group ended and its code.
async fn announced_end_of<B: Backend>(
    backend: &crate::conformance::FaultyBackend<B>,
    events: &mut crate::types::EventStream,
    id: CallId,
    way: &str,
) -> Result<Vec<(String, OutcomeCode)>, ConformanceError> {
    assert_eq!(
        next_event(events).await?,
        Event::CallChanged {
            call_id: id,
            state: CallState::Running,
        },
        "{way} ends a branch of a Broadcast that runs on, which announces the call's change"
    );
    Ok(read(backend, &id)
        .await?
        .unwrap_or_default()
        .into_iter()
        .map(|result| {
            let code = result.outcome.as_ref().map(Outcome::code);
            (result.group, code.unwrap_or(OutcomeCode::Unspecified))
        })
        .collect())
}

async fn f236_every_other_way_a_branch_ends_announces_it<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    f236_queue_expiry(factory).await?;
    f236_failure_the_core_decided(factory).await?;
    f236_lost_attempt(factory).await?;
    f236_stop_grace(factory).await
}

async fn f236_queue_expiry<F: BackendFactory>(factory: &F) -> Result<(), ConformanceError> {
    let queue_ends = later(conformance_start(), 5 * SECOND);
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start_call_until(
        &fixture,
        broadcast_call(conformance_start()),
        &["eu", "us"],
        CollectRule::All,
        queue_ends,
    )
    .await?;
    let id = fleet.call_id();
    fleet.claim_all(backend, &["eu"]).await?;
    let mut events = backend.subscribe(&[Channel::Call(id)]).await?;
    fixture.clock().set(queue_ends)?;
    let expired = backend
        .resolve(queue_expired(
            &fleet.attempt("us", 1),
            OutcomeCode::Overloaded,
            Next::Final,
        ))
        .await?;
    assert!(matches!(expired, Transition::Applied(_)), "{expired:?}");
    assert_eq!(
        announced_end_of(backend, &mut events, id, "the expiry of a queue").await?,
        vec![("us".to_owned(), OutcomeCode::Overloaded)]
    );
    Ok(())
}

async fn f236_failure_the_core_decided<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start(&fixture, &["eu", "us"], CollectRule::All).await?;
    let id = fleet.call_id();
    fleet.claim_all(backend, &["eu", "us"]).await?;
    backend
        .complete(
            &fleet.attempt("eu", 1),
            app_error(true),
            Next::RetryAt(later(conformance_start(), BACKOFF)),
        )
        .await?;
    let mut events = backend.subscribe(&[Channel::Call(id)]).await?;
    fixture.clock().set(later(conformance_start(), BACKOFF))?;
    let failed = backend
        .resolve(Resolve {
            reason: fail(OutcomeCode::NoResponders, ""),
            target: ResolveTarget::Branch {
                call_id: id,
                branch: branch_of_group("eu"),
                attempt: number(2),
            },
            next: Next::Final,
        })
        .await?;
    assert!(matches!(failed, Transition::Applied(_)), "{failed:?}");
    assert_eq!(
        announced_end_of(backend, &mut events, id, "a failure the core decided").await?,
        vec![("eu".to_owned(), OutcomeCode::NoResponders)]
    );
    Ok(())
}

async fn f236_lost_attempt<F: BackendFactory>(factory: &F) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start(&fixture, &["eu", "us"], CollectRule::All).await?;
    let id = fleet.call_id();
    fleet.claim_all(backend, &["eu", "us"]).await?;
    let mut events = backend.subscribe(&[Channel::Call(id)]).await?;
    fixture
        .clock()
        .set(later(conformance_start(), ATTEMPT_LEASE_TTL))?;
    let lost = backend
        .resolve(of_attempt(
            ResolveReason::AttemptLost,
            &fleet.attempt("us", 1),
            Next::Final,
        ))
        .await?;
    assert!(matches!(lost, Transition::Applied(_)), "{lost:?}");
    assert_eq!(
        announced_end_of(
            backend,
            &mut events,
            id,
            "a lost attempt with nothing left to try"
        )
        .await?,
        vec![("us".to_owned(), OutcomeCode::ResponderLost)]
    );

    Ok(())
}

async fn f236_stop_grace<F: BackendFactory>(factory: &F) -> Result<(), ConformanceError> {
    let grace = 5 * SECOND;
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut call = broadcast_call(conformance_start());
    call.record.stop_grace_ms = 5_000;
    let fleet = start_call(&fixture, call, &["eu", "us"], CollectRule::All).await?;
    let id = fleet.call_id();
    fleet.claim_all(backend, &["eu", "us"]).await?;
    backend.cancel(by_id(id), cancel_request()).await?;
    let mut events = backend.subscribe(&[Channel::Call(id)]).await?;
    let record = fleet.record(backend).await?;
    assert_eq!(
        [branch(&record, "eu")?, branch(&record, "us")?]
            .map(|stopping| (stopping.state, stopping.outcome.as_ref().map(Outcome::code))),
        [(CallState::Running, None); 2],
        "both branches wait out their stop grace with no outcome of their own"
    );
    let decided_by_the_cancel = read(backend, &id).await?;
    fixture.clock().set(later(conformance_start(), grace))?;
    let ended = backend
        .resolve(of_attempt(
            ResolveReason::StopGraceExpired,
            &fleet.attempt("eu", 1),
            Next::Final,
        ))
        .await?;
    assert!(matches!(ended, Transition::Applied(_)), "{ended:?}");
    assert_eq!(
        announced_end_of(backend, &mut events, id, "the end of a stop grace").await?,
        vec![
            ("eu".to_owned(), OutcomeCode::Cancelled),
            ("us".to_owned(), OutcomeCode::Cancelled)
        ]
    );
    let record = fleet.record(backend).await?;
    assert_eq!(
        [branch(&record, "eu")?, branch(&record, "us")?]
            .map(|stopping| (stopping.state, stopping.outcome.as_ref().map(Outcome::code))),
        [
            (CallState::Completed, Some(OutcomeCode::Cancelled)),
            (CallState::Running, None)
        ],
        "the end of the stop grace ended the branch whose attempt it resolved and no other"
    );
    assert_eq!(
        read(backend, &id).await?,
        decided_by_the_cancel,
        "the read is the snapshot the cancel decided, which the end of a stop grace does not change"
    );
    Ok(())
}

/// A Broadcast with a running attempt on each of `names`, so that the step under test decides it with no branch
/// ended.
async fn alone_and_running<B: Backend>(
    fixture: &ConformanceFixture<B>,
    names: &[&str],
    rule: CollectRule,
) -> Result<Fleet, ConformanceError> {
    let fleet = start(fixture, names, rule).await?;
    fleet.claim_all(fixture.backend(), names).await?;
    Ok(fleet)
}

/// A notice no step of the call publishes, put on the call's channel after `step`: the next event read is that
/// notice only if `step` announced nothing after what the test has read.
async fn nothing_follows<B: Backend>(
    backend: &crate::conformance::FaultyBackend<B>,
    events: &mut crate::types::EventStream,
    id: CallId,
    step: &str,
) -> Result<(), ConformanceError> {
    let marker = Event::CallChanged {
        call_id: id,
        state: CallState::Admitted,
    };
    backend.notify(Channel::Call(id), marker.clone()).await?;
    assert_eq!(
        next_event(events).await?,
        marker,
        "{step} announced the call's completion once and nothing after it"
    );
    Ok(())
}

async fn announced_running(
    events: &mut crate::types::EventStream,
    id: CallId,
    decision: &str,
) -> Result<(), ConformanceError> {
    assert_eq!(
        next_event(events).await?,
        Event::CallChanged {
            call_id: id,
            state: CallState::Running,
        },
        "{decision} announces the call's change"
    );
    Ok(())
}

async fn completes_next<B: Backend>(
    backend: &crate::conformance::FaultyBackend<B>,
    events: &mut crate::types::EventStream,
    id: CallId,
    decision: &str,
) -> Result<(), ConformanceError> {
    assert_eq!(
        next_event(events).await?,
        Event::CallChanged {
            call_id: id,
            state: CallState::Completed,
        },
        "after {decision} the next change announced is the call's completion, so the decision was announced once"
    );
    nothing_follows(backend, events, id, decision).await
}

pub async fn f237_the_step_that_decides_a_broadcast_announces_the_call_once_whether_or_not_a_branch_ended<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = alone_and_running(&fixture, &["eu"], CollectRule::All).await?;
    let id = fleet.call_id();
    let mut events = backend.subscribe(&[Channel::Call(id)]).await?;
    fixture.clock().set(fleet.call.deadline())?;
    backend.resolve(deadline_of(id)).await?;
    let record = fleet.record(backend).await?;
    assert_eq!(
        (record.state, record.decided_outcome.is_some()),
        (CallState::Running, true),
        "the deadline decided the Broadcast while its only branch is still stopping"
    );
    announced_running(&mut events, id, "the deadline with every branch running").await?;
    fleet
        .finish(backend, "eu", AttemptResult::Cancelled)
        .await?;
    completes_next(
        backend,
        &mut events,
        id,
        "the deadline with every branch running",
    )
    .await?;

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = alone_and_running(&fixture, &["eu"], CollectRule::All).await?;
    let id = fleet.call_id();
    let mut events = backend.subscribe(&[Channel::Call(id)]).await?;
    backend.cancel(by_id(id), cancel_request()).await?;
    let record = fleet.record(backend).await?;
    assert_eq!(
        (record.state, record.decided_outcome.is_some()),
        (CallState::Running, true),
        "the cancel decided the Broadcast while its only branch is still stopping"
    );
    announced_running(&mut events, id, "a cancel with every branch running").await?;
    fleet
        .finish(backend, "eu", AttemptResult::Cancelled)
        .await?;
    completes_next(
        backend,
        &mut events,
        id,
        "a cancel with every branch running",
    )
    .await?;

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = alone_and_running(&fixture, &["eu", "us"], CollectRule::FirstOk).await?;
    let id = fleet.call_id();
    let mut events = backend.subscribe(&[Channel::Call(id)]).await?;
    fleet.finish(backend, "eu", ok_result("e")).await?;
    announced_running(&mut events, id, "the OK that decides a FIRST_OK Broadcast").await?;
    fleet
        .finish(backend, "us", AttemptResult::Cancelled)
        .await?;
    completes_next(
        backend,
        &mut events,
        id,
        "the OK that decides a FIRST_OK Broadcast",
    )
    .await?;

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start(&fixture, &["eu", "us"], CollectRule::All).await?;
    let id = fleet.call_id();
    fleet.claim_all(backend, &["eu"]).await?;
    let mut events = backend.subscribe(&[Channel::Call(id)]).await?;
    fixture.clock().set(fleet.call.deadline())?;
    backend.resolve(deadline_of(id)).await?;
    announced_running(
        &mut events,
        id,
        "the deadline that ends a queued branch and stops a running one",
    )
    .await?;
    fleet
        .finish(backend, "eu", AttemptResult::Cancelled)
        .await?;
    completes_next(
        backend,
        &mut events,
        id,
        "the deadline that ends a queued branch and stops a running one",
    )
    .await?;
    Ok(())
}

/// Finishes the last branch of `fleet`, which decides the Broadcast, and answers the branches read at the
/// decision and the ones the stored result keeps.
async fn decided_by_the_last_branch<B: Backend>(
    backend: &crate::conformance::FaultyBackend<B>,
    fleet: &Fleet,
    last: &str,
) -> Result<(Vec<BranchResult>, Vec<BranchResult>), ConformanceError> {
    let id = fleet.call_id();
    fleet.finish(backend, last, ok_result("last")).await?;
    let record = fleet.record(backend).await?;
    let decided = record
        .decided_outcome
        .ok_or(ConformanceError::Setup {
            what: "the last branch to end decides an ALL Broadcast",
        })?
        .branches;
    assert_eq!(
        record.state,
        CallState::Completed,
        "no branch is left to stop, so the decision completes the call"
    );
    assert_eq!(
        read(backend, &id).await?,
        Some(decided.clone()),
        "after the decision the read is the decided snapshot"
    );
    let stored = backend
        .result(&id)
        .await?
        .map(|stored| stored.branches)
        .ok_or(ConformanceError::Setup {
            what: "a completed Broadcast keeps its result",
        })?;
    Ok((decided, stored))
}

pub async fn f238_a_branch_read_before_the_decision_has_the_outcome_and_the_response_the_decision_and_the_stored_result_carry<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start(&fixture, &["eu", "us", "ap"], CollectRule::All).await?;
    let id = fleet.call_id();
    fleet.claim_all(backend, &["eu", "us", "ap"]).await?;
    fleet.finish(backend, "eu", ok_result("e")).await?;
    fleet.finish(backend, "us", app_error(false)).await?;
    let failed = branch(&fleet.record(backend).await?, "us")?.outcome.clone();
    let before = read(backend, &id).await?.unwrap_or_default();
    assert_eq!(
        before,
        vec![
            ended(id, "eu", "e"),
            BranchResult {
                group: "us".to_owned(),
                outcome: failed,
                payload: Vec::new(),
            },
        ],
        "an OK with its response and a failure without one, both read before the decision"
    );

    let (decided, stored) = decided_by_the_last_branch(backend, &fleet, "ap").await?;
    assert_eq!(
        decided.get(..2),
        Some(before.as_slice()),
        "the decided snapshot carries the two branches as they were read"
    );
    assert_eq!(
        decided.get(2),
        Some(&ended(id, "ap", "last")),
        "and the branch that decided, after them"
    );
    assert_eq!(decided.len(), 3);
    assert_eq!(
        stored, decided,
        "the stored result carries the branches the decision fixed, response of each included"
    );
    f238_an_older_attempts_late_ok_that_won_the_branch(factory).await
}

async fn f238_an_older_attempts_late_ok_that_won_the_branch<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let retry_at = later(conformance_start(), 20 * SECOND);
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut call = broadcast_call(conformance_start());
    if let Some(policy) = call.record.policy.as_mut() {
        policy.attempt_timeout_ms = Some(10_000);
    }
    let fleet = start_call(&fixture, call, &["eu", "us", "ap"], CollectRule::All).await?;
    let id = fleet.call_id();
    fleet.claim_all(backend, &["eu", "us", "ap"]).await?;
    fixture
        .clock()
        .set(later(conformance_start(), 10 * SECOND))?;
    backend
        .resolve(timed_out(
            &fleet.attempt("eu", 1),
            Next::StopAndRetryAt(retry_at),
        ))
        .await?;
    fleet.finish(backend, "eu", ok_result("late")).await?;
    fleet.finish(backend, "us", ok_result("u")).await?;
    let before = read(backend, &id).await?.unwrap_or_default();
    assert_eq!(
        before
            .iter()
            .map(|result| {
                let outcome = result.outcome.as_ref();
                (
                    result.group.as_str(),
                    outcome.map(Outcome::code),
                    outcome.map(|outcome| outcome.attempts),
                    result.payload.as_slice(),
                )
            })
            .collect::<Vec<_>>(),
        vec![
            ("eu", Some(OutcomeCode::Ok), Some(1), b"late".as_slice()),
            ("us", Some(OutcomeCode::Ok), Some(1), b"u".as_slice()),
        ],
        "the late OK of the older attempt won the branch before the decision"
    );

    let (decided, stored) = decided_by_the_last_branch(backend, &fleet, "ap").await?;
    assert_eq!(
        decided.get(..2),
        Some(before.as_slice()),
        "the decided snapshot carries the branch the late OK won as it was read"
    );
    assert_eq!(
        stored, decided,
        "and so does the stored result, with the response of the older attempt"
    );
    Ok(())
}

pub async fn f242_the_groups_a_reader_already_has_are_not_read_again_and_the_rest_keep_their_order<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start(&fixture, &["eu", "us", "ap"], CollectRule::All).await?;
    let id = fleet.call_id();
    fleet.claim_all(backend, &["eu", "us", "ap"]).await?;
    fleet.finish(backend, "ap", ok_result("a")).await?;
    fleet.finish(backend, "eu", ok_result("e")).await?;
    let eu = ended(id, "eu", "e");
    let ap = ended(id, "ap", "a");

    assert_eq!(
        read_excluding(backend, &id, &[]).await?,
        Some(vec![eu.clone(), ap.clone()]),
        "with nothing excluded every ended branch is read, in the order of the dispatch"
    );
    assert_eq!(
        read_excluding(backend, &id, &["eu"]).await?,
        Some(vec![ap.clone()]),
        "an excluded group is not returned, with its response"
    );
    assert_eq!(
        read_excluding(backend, &id, &["ap"]).await?,
        Some(vec![eu.clone()]),
        "the other group is the one left"
    );
    assert_eq!(
        read_excluding(backend, &id, &["ap", "eu"]).await?,
        Some(Vec::new()),
        "a read that has every ended group returns none, and the call still exists"
    );
    assert_eq!(
        read_excluding(backend, &id, &["us"]).await?,
        Some(vec![eu.clone(), ap.clone()]),
        "excluding a group that has not ended hides nothing that ended"
    );
    assert_eq!(
        read_excluding(backend, &id, &["nowhere", "eu"]).await?,
        Some(vec![ap]),
        "a group the call does not have is ignored"
    );
    assert_eq!(
        read_excluding(backend, &CallId::generate(), &["eu"]).await?,
        None,
        "an unknown call has no record whatever is excluded"
    );
    f242_the_decided_snapshot_is_complete_as_a_set_when_the_excluded_groups_are_added_back(factory)
        .await
}

async fn f242_the_decided_snapshot_is_complete_as_a_set_when_the_excluded_groups_are_added_back<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let fleet = start(&fixture, &["eu", "us", "ap"], CollectRule::FirstOk).await?;
    let id = fleet.call_id();
    fleet.claim_all(backend, &["eu", "us"]).await?;
    fleet.finish(backend, "eu", ok_result("e")).await?;
    let decided = fleet
        .record(backend)
        .await?
        .decided_outcome
        .ok_or(ConformanceError::Setup {
            what: "the first OK decides a FIRST_OK Broadcast",
        })?
        .branches;

    let rest = read_excluding(backend, &id, &["eu"])
        .await?
        .unwrap_or_default();
    assert_eq!(
        rest,
        decided.iter().skip(1).cloned().collect::<Vec<_>>(),
        "after the decision the excluded group is left out and the others keep the order of the snapshot"
    );
    let mut added_back = rest;
    added_back.insert(0, ended(id, "eu", "e"));
    assert_eq!(
        added_back, decided,
        "the excluded groups added back make the whole decided snapshot"
    );
    assert_eq!(
        read_excluding(backend, &id, &["eu", "us", "ap"]).await?,
        Some(Vec::new()),
        "a read that has every group of the snapshot returns none"
    );
    Ok(())
}
