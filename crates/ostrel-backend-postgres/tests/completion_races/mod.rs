//! The completion of a call against a real server, each contested point held open on a second connection: the
//! call row is held by a gate, each racer is seen waiting for it in the server's activity view before the next
//! starts, and the gate is released only then. The order the racers take the row in is therefore the order they
//! were started in. A point where the order matters is tested in each order, by a pair of tests or by one test
//! that plays both orders on a fresh server each; a point that only needs one racer to hold the row while another
//! meets it is held by that racer itself, the gate holding a row the racer needs after it has taken the call row.

use std::num::NonZeroU64;
use std::sync::Arc;
use std::time::Duration;

use crate::admission::call;
use crate::contention::{CONDITION_WITHIN, Gate, Rig, done, registration, rig};
use crate::queues::{claiming, lock_call, to_group};
use bytes::Bytes;
use ostrel_backend::types::{
    AttemptProgress, AttemptResult, AttemptState, CallSelector, CallState, CancelRequest,
    CancelResult, CollectRule, Completion, DedupSpec, DispatchSpec, Made, Next, Registration,
    ReportId, ReportedProgress, Resolve, ResolveReason, ResolveTarget, SpanId, Target, Transition,
};
use ostrel_backend::{Backend, BackendError, BoxError, Clock};
use ostrel_gateway_proto::identifiers::{AttemptNumber, AttemptRef, Branch, CallId, GroupName};
use ostrel_gateway_proto::ostrel::gateway::v1::{Outcome, OutcomeCode, Progress};
use ostrel_values::Ts;
use tokio::task::JoinHandle;

const ATTEMPT_TIMEOUT_MS: u64 = 10_000;

/// A call whose first attempt is claimed and running.
struct Scene {
    call_id: CallId,
    attempt: AttemptRef,
    responder: Registration,
}

/// A running attempt of a call that times its attempts out.
async fn running(rig: &Rig) -> Result<Scene, BoxError> {
    running_claimed_as(rig, "claim-1").await
}

async fn running_claimed_as(rig: &Rig, claim_id: &str) -> Result<Scene, BoxError> {
    running_with(rig, claim_id, None).await
}

fn dedup_of(request: u8) -> DedupSpec {
    DedupSpec {
        scope_hash: [1; 32],
        key_hash: [2; 32],
        request_hash: [request; 32],
    }
}

async fn running_with(
    rig: &Rig,
    claim_id: &str,
    dedup: Option<DedupSpec>,
) -> Result<Scene, BoxError> {
    let responder = registration(ostrel_values::NodeId::generate())?;
    rig.backend.register(responder.clone()).await?;
    let mut new = call(None)?;
    new.record
        .policy
        .as_mut()
        .ok_or("a sample call has a policy")?
        .attempt_timeout_ms = Some(ATTEMPT_TIMEOUT_MS);
    new.dedup = dedup;
    rig.backend.admit(new.clone()).await?;
    rig.backend
        .dispatch(&new.call_id, to_group("default", 1)?)
        .await?;
    let claimed = rig
        .backend
        .claim_invocations(claiming(&responder, claim_id, 1)?)
        .await?;
    let attempt = claimed
        .invocations
        .first()
        .ok_or("the claim took no invocation")?
        .attempt_ref
        .clone();
    Ok(Scene {
        call_id: new.call_id,
        attempt,
        responder,
    })
}

fn micros(rig: &Rig, after: Duration) -> Result<Ts, BoxError> {
    Ok(Ts::try_from(
        rig.clock.now().unix_micros() + i64::try_from(after.as_micros())?,
    )?)
}

/// The first attempt stopped for its timeout with a retry due a second later, and the clock past that second: the
/// call backs off, its second attempt may be dispatched, and the first still stops.
async fn backing_off_while_the_first_attempt_stops(rig: &Rig) -> Result<Scene, BoxError> {
    let scene = running(rig).await?;
    rig.clock
        .advance(Duration::from_millis(ATTEMPT_TIMEOUT_MS + 1_000))?;
    let due = micros(rig, Duration::from_secs(1))?;
    let stopped = rig
        .backend
        .resolve(Resolve {
            reason: ResolveReason::AttemptTimedOut,
            target: ResolveTarget::Attempt(scene.attempt.clone()),
            next: Next::StopAndRetryAt(due),
        })
        .await?;
    assert!(matches!(stopped, Transition::Applied(_)), "{stopped:?}");
    rig.clock.advance(Duration::from_secs(2))?;
    Ok(scene)
}

fn second_attempt(rig: &Rig) -> Result<DispatchSpec, BoxError> {
    Ok(DispatchSpec {
        target: Target::Group {
            branch: Branch::Unicast,
            group: "default".parse::<GroupName>()?,
            span_id: SpanId::try_from([9; 8])?,
        },
        attempt: AttemptNumber::try_from(2)?,
        queue_expires_at: micros(rig, Duration::from_secs(20))?,
        avoid_session: None,
        collect: None,
        prefer: None,
    })
}

fn winning_result() -> AttemptResult {
    AttemptResult::Ok {
        result: Bytes::from_static(b"done"),
    }
}

async fn queued_invocations(rig: &Rig, call_id: &CallId) -> Result<i64, BoxError> {
    rig.count(&format!(
        "SELECT count(*) FROM \"{}\".invocations WHERE call_id = '{call_id}'",
        rig.schema
    ))
    .await
}

fn completing(rig: &Rig, attempt: &AttemptRef) -> JoinHandle<Result<Completion, BackendError>> {
    let backend = Arc::clone(&rig.backend);
    let attempt = attempt.clone();
    tokio::spawn(async move {
        backend
            .complete(&attempt, winning_result(), Next::Final)
            .await
    })
}

fn dispatching(
    rig: &Rig,
    call_id: CallId,
) -> Result<JoinHandle<Result<Transition, BackendError>>, BoxError> {
    let backend = Arc::clone(&rig.backend);
    let spec = second_attempt(rig)?;
    Ok(tokio::spawn(async move {
        backend.dispatch(&call_id, spec).await
    }))
}

fn cancelling(rig: &Rig, call_id: CallId) -> JoinHandle<Result<CancelResult, BackendError>> {
    let backend = Arc::clone(&rig.backend);
    tokio::spawn(async move {
        backend
            .cancel(
                CallSelector::CallId(call_id),
                CancelRequest {
                    reason: "no longer wanted".to_owned(),
                    by: "test".to_owned(),
                },
            )
            .await
    })
}

async fn state_and_outcome(
    rig: &Rig,
    call_id: &CallId,
) -> Result<(CallState, Option<OutcomeCode>), BoxError> {
    let record = rig.backend.call(call_id).await?.ok_or("the call is gone")?;
    Ok((record.state, record.outcome.map(|outcome| outcome.code())))
}

/// Holds the call row on a gate and answers the gate and a watcher of the activity view.
async fn holding(rig: &Rig, call_id: &CallId) -> Result<(Gate, Gate), BoxError> {
    let gate = rig.gate().await?;
    lock_call(&gate, rig, call_id).await?;
    Ok((gate, rig.watcher().await?))
}

#[tokio::test]
async fn a_claim_that_meets_the_call_a_completion_holds_passes_it_over_and_finds_it_complete_once_released()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(60)).await?;
    let scene = running_with(&rig, "claim-1", Some(dedup_of(1))).await?;
    rig.clock
        .advance(Duration::from_millis(ATTEMPT_TIMEOUT_MS + 1_000))?;
    let due = micros(&rig, Duration::from_secs(1))?;
    let stopped = rig
        .backend
        .resolve(Resolve {
            reason: ResolveReason::AttemptTimedOut,
            target: ResolveTarget::Attempt(scene.attempt.clone()),
            next: Next::StopAndRetryAt(due),
        })
        .await?;
    assert!(matches!(stopped, Transition::Applied(_)), "{stopped:?}");
    rig.clock.advance(Duration::from_secs(2))?;
    rig.backend
        .dispatch(&scene.call_id, second_attempt(&rig)?)
        .await?;
    let gate = rig.gate().await?;
    gate.client
        .batch_execute(&format!(
            "SELECT 1 FROM \"{}\".dedup_records WHERE call_id = '{}' FOR UPDATE",
            rig.schema, scene.call_id
        ))
        .await?;
    let watcher = rig.watcher().await?;
    let mut completion = completing(&rig, &scene.attempt);
    rig.until_waiting_in(&watcher, "complete_attempt", &mut completion)
        .await?;

    let while_held = rig
        .backend
        .claim_invocations(claiming(&scene.responder, "claim-2", 1)?)
        .await?;
    let still_queued = queued_invocations(&rig, &scene.call_id).await?;
    gate.client.batch_execute("ROLLBACK").await?;
    let completed = done(completion).await??;
    let left_queued = queued_invocations(&rig, &scene.call_id).await?;
    let after = rig
        .backend
        .claim_invocations(claiming(&scene.responder, "claim-3", 1)?)
        .await?;

    assert_eq!(
        while_held.invocations.len(),
        0,
        "the claim passes over the call row the waiting completion holds, though the invocation still reads as queued"
    );
    assert_eq!(
        still_queued, 1,
        "the completion's dequeue of the invocation is uncommitted, so the invocation still reads as queued"
    );
    assert!(
        matches!(completed, Completion::Accepted { is_final: true, .. }),
        "{completed:?}"
    );
    assert_eq!(
        left_queued, 0,
        "the completion deleted the invocation itself"
    );
    assert_eq!(after.invocations.len(), 0);
    assert_eq!(
        state_and_outcome(&rig, &scene.call_id).await?,
        (CallState::Completed, Some(OutcomeCode::Ok))
    );
    Ok(())
}

#[tokio::test]
async fn a_completion_that_comes_after_the_claim_of_the_second_attempt_ends_that_attempt_with_the_call()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(60)).await?;
    let scene = backing_off_while_the_first_attempt_stops(&rig).await?;
    rig.backend
        .dispatch(&scene.call_id, second_attempt(&rig)?)
        .await?;
    let claimed = rig
        .backend
        .claim_invocations(claiming(&scene.responder, "claim-2", 1)?)
        .await?;

    let completed = rig
        .backend
        .complete(&scene.attempt, winning_result(), Next::Final)
        .await?;

    assert_eq!(
        claimed.invocations.len(),
        1,
        "the second attempt was claimed first"
    );
    let Completion::Accepted { is_final, moved } = completed else {
        return Err(format!("{completed:?}").into());
    };
    assert!(is_final);
    let ended: Vec<u32> = moved
        .attempts
        .iter()
        .filter(|attempt| attempt.ended_it())
        .map(|attempt| attempt.attempt.attempt.get())
        .collect();
    assert_eq!(ended, vec![1, 2], "the winning result ends both attempts");
    assert_eq!(
        state_and_outcome(&rig, &scene.call_id).await?,
        (CallState::Completed, Some(OutcomeCode::Ok))
    );
    Ok(())
}

#[tokio::test]
async fn a_dispatch_that_takes_the_call_row_before_a_completion_is_applied_and_the_completion_then_dequeues_it()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(60)).await?;
    let scene = backing_off_while_the_first_attempt_stops(&rig).await?;
    let (gate, watcher) = holding(&rig, &scene.call_id).await?;
    let mut dispatch = dispatching(&rig, scene.call_id)?;
    rig.until_waiting_in(&watcher, "dispatch_call", &mut dispatch)
        .await?;
    let mut completion = completing(&rig, &scene.attempt);
    rig.until_waiting_in(&watcher, "complete_attempt", &mut completion)
        .await?;

    gate.client.batch_execute("ROLLBACK").await?;
    let dispatched = done(dispatch).await??;
    let completed = done(completion).await??;

    assert!(
        matches!(dispatched, Transition::Applied(_)),
        "{dispatched:?}"
    );
    assert!(
        matches!(completed, Completion::Accepted { is_final: true, .. }),
        "{completed:?}"
    );
    assert_eq!(queued_invocations(&rig, &scene.call_id).await?, 0);
    assert_eq!(
        state_and_outcome(&rig, &scene.call_id).await?,
        (CallState::Completed, Some(OutcomeCode::Ok))
    );
    Ok(())
}

#[tokio::test]
async fn a_dispatch_that_takes_the_call_row_after_a_completion_is_stale_and_queues_nothing()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(60)).await?;
    let scene = backing_off_while_the_first_attempt_stops(&rig).await?;
    let (gate, watcher) = holding(&rig, &scene.call_id).await?;
    let mut completion = completing(&rig, &scene.attempt);
    rig.until_waiting_in(&watcher, "complete_attempt", &mut completion)
        .await?;
    let mut dispatch = dispatching(&rig, scene.call_id)?;
    rig.until_waiting_in(&watcher, "dispatch_call", &mut dispatch)
        .await?;

    gate.client.batch_execute("ROLLBACK").await?;
    let completed = done(completion).await??;
    let dispatched = done(dispatch).await??;

    assert!(
        matches!(completed, Completion::Accepted { is_final: true, .. }),
        "{completed:?}"
    );
    assert_eq!(dispatched, Transition::Stale);
    assert_eq!(queued_invocations(&rig, &scene.call_id).await?, 0);
    assert_eq!(
        state_and_outcome(&rig, &scene.call_id).await?,
        (CallState::Completed, Some(OutcomeCode::Ok))
    );
    Ok(())
}

#[tokio::test]
async fn a_cancel_that_takes_the_call_row_before_a_completion_stops_the_attempt_and_the_result_still_wins()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(60)).await?;
    let scene = running(&rig).await?;
    let (gate, watcher) = holding(&rig, &scene.call_id).await?;
    let mut cancel = cancelling(&rig, scene.call_id);
    rig.until_waiting_in(&watcher, "cancel_call", &mut cancel)
        .await?;
    let mut completion = completing(&rig, &scene.attempt);
    rig.until_waiting_in(&watcher, "complete_attempt", &mut completion)
        .await?;

    gate.client.batch_execute("ROLLBACK").await?;
    let cancelled = done(cancel).await??;
    let completed = done(completion).await??;

    assert!(
        matches!(cancelled, CancelResult::Stopping { .. }),
        "{cancelled:?}"
    );
    assert!(
        matches!(completed, Completion::Accepted { is_final: true, .. }),
        "{completed:?}"
    );
    assert_eq!(
        state_and_outcome(&rig, &scene.call_id).await?,
        (CallState::Completed, Some(OutcomeCode::Ok))
    );
    Ok(())
}

#[tokio::test]
async fn a_cancel_that_takes_the_call_row_after_a_completion_finds_the_call_finished_with_the_result()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(60)).await?;
    let scene = running(&rig).await?;
    let (gate, watcher) = holding(&rig, &scene.call_id).await?;
    let mut completion = completing(&rig, &scene.attempt);
    rig.until_waiting_in(&watcher, "complete_attempt", &mut completion)
        .await?;
    let mut cancel = cancelling(&rig, scene.call_id);
    rig.until_waiting_in(&watcher, "cancel_call", &mut cancel)
        .await?;

    gate.client.batch_execute("ROLLBACK").await?;
    let completed = done(completion).await??;
    let cancelled = done(cancel).await??;

    assert!(
        matches!(completed, Completion::Accepted { is_final: true, .. }),
        "{completed:?}"
    );
    let CancelResult::Finished { outcome, .. } = cancelled else {
        return Err(format!("{cancelled:?}").into());
    };
    assert_eq!(outcome.code(), OutcomeCode::Ok);
    Ok(())
}

/// Two running calls, the first by call id the one a heartbeat batch locks first: its first attempt stops for its
/// timeout and it backs off, and its second attempt waits in the queue of its group.
async fn a_queued_retry_ahead_of_another_running_call(
    rig: &Rig,
) -> Result<(Scene, Scene), BoxError> {
    let one = running_claimed_as(rig, "claim-1").await?;
    let other = running_claimed_as(rig, "claim-other").await?;
    let (first, last) = if one.call_id.to_string() < other.call_id.to_string() {
        (one, other)
    } else {
        (other, one)
    };
    rig.clock
        .advance(Duration::from_millis(ATTEMPT_TIMEOUT_MS + 1_000))?;
    let due = micros(rig, Duration::from_secs(1))?;
    let stopped = rig
        .backend
        .resolve(Resolve {
            reason: ResolveReason::AttemptTimedOut,
            target: ResolveTarget::Attempt(first.attempt.clone()),
            next: Next::StopAndRetryAt(due),
        })
        .await?;
    assert!(matches!(stopped, Transition::Applied(_)), "{stopped:?}");
    rig.clock.advance(Duration::from_secs(2))?;
    let dispatched = rig
        .backend
        .dispatch(&first.call_id, second_attempt(rig)?)
        .await?;
    assert!(
        matches!(dispatched, Transition::Applied(_)),
        "{dispatched:?}"
    );
    Ok((first, last))
}

fn heartbeat_of(scene: &Scene) -> AttemptProgress {
    AttemptProgress {
        attempt_ref: scene.attempt.clone(),
        session_id: scene.responder.session_id.clone(),
        node_id: scene.responder.node_id,
        lease_ttl: Duration::from_secs(30),
        progress: None,
    }
}

fn reporting_heartbeat_of(scene: &Scene) -> AttemptProgress {
    AttemptProgress {
        progress: Some(ReportedProgress {
            id: ReportId::from_nonzero(NonZeroU64::MIN),
            progress: Progress {
                percent: Some(10),
                message: "ten".to_owned(),
                at: None,
            },
        }),
        ..heartbeat_of(scene)
    }
}

/// A gate that holds the attempt row of a call and not its call row, as a renewal of its lease does.
async fn holding_attempt(rig: &Rig, scene: &Scene) -> Result<(Gate, Gate), BoxError> {
    let gate = rig.gate().await?;
    gate.client
        .batch_execute(&format!(
            "SELECT 1 FROM \"{}\".attempts WHERE call_id = '{}' AND ended_at IS NULL FOR UPDATE",
            rig.schema, scene.call_id
        ))
        .await?;
    Ok((gate, rig.watcher().await?))
}

#[tokio::test]
async fn a_claim_that_meets_a_call_a_reporting_heartbeat_batch_holds_passes_it_over_and_a_fresh_claim_from_the_head_takes_it()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(60)).await?;
    let (first, last) = a_queued_retry_ahead_of_another_running_call(&rig).await?;
    let (gate, watcher) = holding(&rig, &last.call_id).await?;
    let backend = Arc::clone(&rig.backend);
    let batch = vec![
        reporting_heartbeat_of(&first),
        reporting_heartbeat_of(&last),
    ];
    let mut heartbeat = tokio::spawn(async move { backend.progress(&batch).await });
    rig.until_waiting_in(&watcher, "progress_attempts", &mut heartbeat)
        .await?;

    let while_held = rig
        .backend
        .claim_invocations(claiming(&first.responder, "claim-2", 1)?)
        .await?;
    gate.client.batch_execute("ROLLBACK").await?;
    let states = done(heartbeat).await??;
    let after = rig
        .backend
        .claim_invocations(claiming(&first.responder, "claim-3", 1)?)
        .await?;

    assert_eq!(
        while_held.invocations.len(),
        0,
        "the call the batch locked while it waited for the next one is passed over"
    );
    assert_eq!(
        states,
        vec![
            AttemptState::CancelRequested {
                reason: "ATTEMPT_TIMEOUT".to_owned()
            },
            AttemptState::Running
        ]
    );
    assert_eq!(after.invocations.len(), 1, "the next claim takes it");
    Ok(())
}

#[tokio::test]
async fn a_claim_takes_a_call_whose_attempt_a_renewal_only_heartbeat_batch_holds_and_the_batch_still_answers()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(60)).await?;
    let (first, last) = a_queued_retry_ahead_of_another_running_call(&rig).await?;
    let (gate, watcher) = holding_attempt(&rig, &last).await?;
    let mut heartbeat = heartbeating(&rig, vec![heartbeat_of(&first), heartbeat_of(&last)]);
    rig.until_waiting_in(&watcher, "progress_attempts", &mut heartbeat)
        .await?;

    let while_held = rig
        .backend
        .claim_invocations(claiming(&first.responder, "claim-2", 1)?)
        .await?;
    gate.client.batch_execute("ROLLBACK").await?;
    let states = done(heartbeat).await??;

    assert_eq!(
        while_held.invocations.len(),
        1,
        "a batch that only renews leases holds no call row, so the claim takes the queued attempt"
    );
    assert_eq!(
        states,
        vec![
            AttemptState::CancelRequested {
                reason: "ATTEMPT_TIMEOUT".to_owned()
            },
            AttemptState::Running
        ]
    );
    Ok(())
}

#[tokio::test]
async fn a_renewal_only_heartbeat_batch_waits_for_a_completion_of_its_attempt_and_answers_what_the_order_decides()
-> Result<(), BoxError> {
    for heartbeat_first in [true, false] {
        let rig = rig(Duration::from_secs(60)).await?;
        let scene = running(&rig).await?;
        let (gate, watcher) = holding_attempt(&rig, &scene).await?;
        let batch = vec![heartbeat_of(&scene)];
        let mut heartbeat;
        let completion;
        let backend = Arc::clone(&rig.backend);
        let attempt = scene.attempt.clone();
        let complete = move || {
            tokio::spawn(async move {
                backend
                    .complete(&attempt, winning_result(), Next::Final)
                    .await
            })
        };
        if heartbeat_first {
            heartbeat = heartbeating(&rig, batch);
            rig.until_waiting_in(&watcher, "progress_attempts", &mut heartbeat)
                .await?;
            let mut started = complete();
            rig.until_waiting_in(&watcher, "complete_attempt", &mut started)
                .await?;
            completion = started;
        } else {
            let mut started = complete();
            rig.until_waiting_in(&watcher, "complete_attempt", &mut started)
                .await?;
            heartbeat = heartbeating(&rig, batch);
            completion = started;
            until_waiting_count(&rig, &watcher, "progress_attempts", 1).await?;
        }
        gate.client.batch_execute("ROLLBACK").await?;
        let states = done(heartbeat).await??;
        done(completion).await??;
        assert_eq!(
            states,
            vec![if heartbeat_first {
                AttemptState::Running
            } else {
                AttemptState::Gone
            }],
            "the heartbeat came first: {heartbeat_first}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_resolution_that_finds_its_call_stale_takes_no_lock_on_the_branches()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(60)).await?;
    let call_id = crate::queues::queued(&rig, 1).await?;
    let gate = rig.gate().await?;
    gate.client
        .batch_execute(&format!(
            "SELECT 1 FROM \"{}\".call_branches WHERE call_id = '{call_id}' FOR UPDATE",
            rig.schema
        ))
        .await?;
    let watcher = rig.watcher().await?;
    let backend = Arc::clone(&rig.backend);
    let resolution = tokio::spawn(async move {
        backend
            .resolve(Resolve {
                reason: ResolveReason::WaitExpired,
                target: ResolveTarget::Call(call_id),
                next: Next::Final,
            })
            .await
    });

    rig.until_waiting_or_ended(&watcher, "resolve_call", &resolution)
        .await?;
    let finished_unwaiting = resolution.is_finished();
    gate.client.batch_execute("ROLLBACK").await?;
    let answered = done(resolution).await??;

    assert!(
        finished_unwaiting,
        "the resolution waited for the rows of the branches before it found the call stale"
    );
    assert_eq!(answered, Transition::Stale);
    Ok(())
}

/// Until at least `count` sessions of the server wait for a lock in a call of `function`.
async fn until_waiting_count(
    rig: &Rig,
    watcher: &Gate,
    function: &str,
    count: i64,
) -> Result<(), BoxError> {
    tokio::time::timeout(CONDITION_WITHIN, async {
        while rig.waiting_in(watcher, function).await? < count {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        Ok::<(), BoxError>(())
    })
    .await?
}

fn resolving(rig: &Rig, resolve: Resolve) -> JoinHandle<Result<Transition, BackendError>> {
    let backend = Arc::clone(&rig.backend);
    tokio::spawn(async move { backend.resolve(resolve).await })
}

fn heartbeating(
    rig: &Rig,
    batch: Vec<AttemptProgress>,
) -> JoinHandle<Result<Vec<AttemptState>, BackendError>> {
    let backend = Arc::clone(&rig.backend);
    tokio::spawn(async move { backend.progress(&batch).await })
}

/// A Broadcast to two groups with each branch's attempt claimed and running.
async fn broadcast_running_in_two_groups(
    rig: &Rig,
    rule: CollectRule,
) -> Result<(CallId, [Scene; 2]), BoxError> {
    let new = crate::call_ends::broadcast()?;
    rig.backend.admit(new.clone()).await?;
    let dispatched = rig
        .backend
        .dispatch(
            &new.call_id,
            crate::call_ends::to_both_regions_collecting(1, rule)?,
        )
        .await?;
    assert!(
        matches!(dispatched, Transition::Applied(_)),
        "{dispatched:?}"
    );
    let mut scenes = Vec::new();
    for (group, claim_id) in [("eu", "claim-eu"), ("us", "claim-us")] {
        let mut responder = registration(ostrel_values::NodeId::generate())?;
        responder.group = group.parse::<GroupName>()?;
        rig.backend.register(responder.clone()).await?;
        let claimed = rig
            .backend
            .claim_invocations(claiming(&responder, claim_id, 1)?)
            .await?;
        let attempt = claimed
            .invocations
            .first()
            .ok_or("the claim took no invocation")?
            .attempt_ref
            .clone();
        scenes.push(Scene {
            call_id: new.call_id,
            attempt,
            responder,
        });
    }
    let [eu, us]: [Scene; 2] = scenes
        .try_into()
        .map_err(|_other: Vec<Scene>| "two branches")?;
    Ok((new.call_id, [eu, us]))
}

#[tokio::test]
async fn the_last_two_branches_of_a_broadcast_completing_at_once_decide_it_once_whichever_takes_the_row_first()
-> Result<(), BoxError> {
    for eu_first in [true, false] {
        let rig = rig(Duration::from_secs(60)).await?;
        let (call_id, [eu, us]) = broadcast_running_in_two_groups(&rig, CollectRule::All).await?;
        let (gate, watcher) = holding(&rig, &call_id).await?;
        let (first, second) = if eu_first { (&eu, &us) } else { (&us, &eu) };
        let mut earlier = completing(&rig, &first.attempt);
        rig.until_waiting_in(&watcher, "complete_attempt", &mut earlier)
            .await?;
        let later = completing(&rig, &second.attempt);
        until_waiting_count(&rig, &watcher, "complete_attempt", 2).await?;

        gate.client.batch_execute("ROLLBACK").await?;
        let earlier = done(earlier).await??;
        let later = done(later).await??;

        let entered = |completion: &Completion| match completion {
            Completion::Accepted { moved, .. } => Ok(moved.call.entered),
            other @ (Completion::AlreadyCompleted | Completion::Gone) => Err(format!("{other:?}")),
        };
        assert_eq!(
            (entered(&earlier)?, entered(&later)?),
            (CallState::Running, CallState::Completed),
            "the branch that took the row second decides the call and ends it (the first took it first: {eu_first})"
        );
        let record = rig
            .backend
            .call(&call_id)
            .await?
            .ok_or("the call is gone")?;
        let decided = record
            .decided_outcome
            .ok_or("the Broadcast decided nothing")?;
        assert_eq!(decided.outcome.code(), OutcomeCode::Ok);
        assert_eq!(decided.outcome.attempts, 2);
        assert_eq!(
            state_and_outcome(&rig, &call_id).await?,
            (CallState::Completed, Some(OutcomeCode::Ok))
        );
    }
    Ok(())
}

#[tokio::test]
async fn two_branches_of_a_first_ok_broadcast_completing_at_once_decide_it_once_by_the_one_that_took_the_row_first()
-> Result<(), BoxError> {
    for eu_first in [true, false] {
        let rig = rig(Duration::from_secs(60)).await?;
        let (call_id, [eu, us]) =
            broadcast_running_in_two_groups(&rig, CollectRule::FirstOk).await?;
        let (gate, watcher) = holding(&rig, &call_id).await?;
        let (first, second) = if eu_first { (&eu, &us) } else { (&us, &eu) };
        let mut earlier = completing(&rig, &first.attempt);
        rig.until_waiting_in(&watcher, "complete_attempt", &mut earlier)
            .await?;
        let later = completing(&rig, &second.attempt);
        until_waiting_count(&rig, &watcher, "complete_attempt", 2).await?;

        gate.client.batch_execute("ROLLBACK").await?;
        let earlier = done(earlier).await??;
        let later = done(later).await??;

        let entered = |completion: &Completion| match completion {
            Completion::Accepted { moved, .. } => Ok(moved.call.entered),
            other @ (Completion::AlreadyCompleted | Completion::Gone) => Err(format!("{other:?}")),
        };
        assert_eq!(
            (entered(&earlier)?, entered(&later)?),
            (CallState::Running, CallState::Completed),
            "the first branch decides and leaves the call running; the second ends it (eu first: {eu_first})"
        );
        let record = rig
            .backend
            .call(&call_id)
            .await?
            .ok_or("the call is gone")?;
        let decided = record
            .decided_outcome
            .ok_or("the Broadcast decided nothing")?;
        let by_group: Vec<(&str, OutcomeCode)> = decided
            .branches
            .iter()
            .filter_map(|result| {
                result
                    .outcome
                    .as_ref()
                    .map(|outcome| (result.group.as_str(), outcome.code()))
            })
            .collect();
        let (winner, loser) = if eu_first { ("eu", "us") } else { ("us", "eu") };
        assert_eq!(decided.outcome.code(), OutcomeCode::Ok);
        assert_eq!(
            by_group
                .iter()
                .filter(|(_, code)| *code == OutcomeCode::Ok)
                .count(),
            1,
            "the decision counts one OK branch, so no second decision replaced it: {by_group:?}"
        );
        assert!(
            by_group.contains(&(winner, OutcomeCode::Ok))
                && by_group.contains(&(loser, OutcomeCode::Cancelled)),
            "the branch that took the row first is the decision's OK, the other is cancelled by the collect: {by_group:?}"
        );
        assert_eq!(
            state_and_outcome(&rig, &call_id).await?,
            (CallState::Completed, Some(OutcomeCode::Ok))
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_completion_and_the_loss_of_its_attempt_decide_the_attempt_once_whichever_takes_the_row_first()
-> Result<(), BoxError> {
    for completion_first in [true, false] {
        let rig = rig(Duration::from_secs(60)).await?;
        let scene = running(&rig).await?;
        rig.clock.advance(Duration::from_secs(31))?;
        let (gate, watcher) = holding(&rig, &scene.call_id).await?;
        let lost = Resolve {
            reason: ResolveReason::AttemptLost,
            target: ResolveTarget::Attempt(scene.attempt.clone()),
            next: Next::Final,
        };
        let (completion, resolution) = if completion_first {
            let mut completion = completing(&rig, &scene.attempt);
            rig.until_waiting_in(&watcher, "complete_attempt", &mut completion)
                .await?;
            let mut resolution = resolving(&rig, lost);
            rig.until_waiting_in(&watcher, "resolve_call", &mut resolution)
                .await?;
            (completion, resolution)
        } else {
            let mut resolution = resolving(&rig, lost);
            rig.until_waiting_in(&watcher, "resolve_call", &mut resolution)
                .await?;
            let mut completion = completing(&rig, &scene.attempt);
            rig.until_waiting_in(&watcher, "complete_attempt", &mut completion)
                .await?;
            (completion, resolution)
        };

        gate.client.batch_execute("ROLLBACK").await?;
        let completed = done(completion).await??;
        let resolved = done(resolution).await??;

        if completion_first {
            assert!(
                matches!(completed, Completion::Accepted { is_final: true, .. }),
                "{completed:?}"
            );
            assert_eq!(resolved, Transition::Stale);
            assert_eq!(
                state_and_outcome(&rig, &scene.call_id).await?,
                (CallState::Completed, Some(OutcomeCode::Ok))
            );
        } else {
            assert!(matches!(resolved, Transition::Applied(_)), "{resolved:?}");
            assert_eq!(completed, Completion::AlreadyCompleted);
            assert_eq!(
                state_and_outcome(&rig, &scene.call_id).await?,
                (CallState::Completed, Some(OutcomeCode::ResponderLost))
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_loss_resolution_that_waits_for_the_attempt_row_of_a_renewal_acts_on_the_lease_the_renewal_leaves()
-> Result<(), BoxError> {
    for renewed in [true, false] {
        let rig = rig(Duration::from_secs(60)).await?;
        let scene = running(&rig).await?;
        rig.clock.advance(Duration::from_secs(31))?;
        let gate = rig.gate().await?;
        gate.client
            .batch_execute(&format!(
                "SELECT 1 FROM \"{schema}\".attempts WHERE call_id = '{call_id}' AND ended_at IS NULL FOR UPDATE;{renewal}",
                schema = rig.schema,
                call_id = scene.call_id,
                renewal = if renewed {
                    format!(
                        "UPDATE \"{}\".attempts SET lease_expires_at = lease_expires_at + 60000000 WHERE call_id = '{}'",
                        rig.schema, scene.call_id
                    )
                } else {
                    String::new()
                }
            ))
            .await?;
        let watcher = rig.watcher().await?;
        let mut resolution = resolving(
            &rig,
            Resolve {
                reason: ResolveReason::AttemptLost,
                target: ResolveTarget::Attempt(scene.attempt.clone()),
                next: Next::Final,
            },
        );
        rig.until_waiting_in(&watcher, "resolve_call", &mut resolution)
            .await?;

        gate.client.batch_execute("COMMIT").await?;
        let resolved = done(resolution).await??;

        if renewed {
            assert_eq!(
                resolved,
                Transition::Stale,
                "the lease the renewal left reaches past now"
            );
            assert_eq!(
                state_and_outcome(&rig, &scene.call_id).await?,
                (CallState::Running, None),
                "the renewed attempt lives"
            );
        } else {
            assert!(matches!(resolved, Transition::Applied(_)), "{resolved:?}");
            assert_eq!(
                state_and_outcome(&rig, &scene.call_id).await?,
                (CallState::Completed, Some(OutcomeCode::ResponderLost))
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_completion_and_the_end_of_the_grace_of_its_stopping_attempt_decide_the_attempt_once_whichever_takes_the_row_first()
-> Result<(), BoxError> {
    for completion_first in [true, false] {
        let rig = rig(Duration::from_secs(60)).await?;
        let scene = stopping_for_its_timeout(&rig).await?;
        let (gate, watcher) = holding(&rig, &scene.call_id).await?;
        let grace = Resolve {
            reason: ResolveReason::StopGraceExpired,
            target: ResolveTarget::Attempt(scene.attempt.clone()),
            next: Next::Final,
        };
        let (completion, resolution) = if completion_first {
            let mut completion = completing(&rig, &scene.attempt);
            rig.until_waiting_in(&watcher, "complete_attempt", &mut completion)
                .await?;
            let mut resolution = resolving(&rig, grace);
            rig.until_waiting_in(&watcher, "resolve_call", &mut resolution)
                .await?;
            (completion, resolution)
        } else {
            let mut resolution = resolving(&rig, grace);
            rig.until_waiting_in(&watcher, "resolve_call", &mut resolution)
                .await?;
            let mut completion = completing(&rig, &scene.attempt);
            rig.until_waiting_in(&watcher, "complete_attempt", &mut completion)
                .await?;
            (completion, resolution)
        };

        gate.client.batch_execute("ROLLBACK").await?;
        let completed = done(completion).await??;
        let resolved = done(resolution).await??;

        if completion_first {
            assert!(
                matches!(completed, Completion::Accepted { is_final: true, .. }),
                "{completed:?}"
            );
            assert_eq!(resolved, Transition::Stale);
            assert_eq!(
                state_and_outcome(&rig, &scene.call_id).await?,
                (CallState::Completed, Some(OutcomeCode::Ok))
            );
        } else {
            assert!(matches!(resolved, Transition::Applied(_)), "{resolved:?}");
            assert_eq!(completed, Completion::AlreadyCompleted);
            assert_eq!(
                state_and_outcome(&rig, &scene.call_id).await?,
                (CallState::Completed, Some(OutcomeCode::DeadlineExceeded))
            );
        }
    }
    Ok(())
}

/// A running attempt that timed out and stops, with its grace over: the end of the grace is due.
async fn stopping_for_its_timeout(rig: &Rig) -> Result<Scene, BoxError> {
    let responder = registration(ostrel_values::NodeId::generate())?;
    rig.backend.register(responder.clone()).await?;
    let mut new = call(None)?;
    new.record.stop_grace_ms = 5_000;
    new.record
        .policy
        .as_mut()
        .ok_or("a sample call has a policy")?
        .attempt_timeout_ms = Some(ATTEMPT_TIMEOUT_MS);
    rig.backend.admit(new.clone()).await?;
    rig.backend
        .dispatch(&new.call_id, to_group("default", 1)?)
        .await?;
    let claimed = rig
        .backend
        .claim_invocations(claiming(&responder, "claim-1", 1)?)
        .await?;
    let attempt = claimed
        .invocations
        .first()
        .ok_or("the claim took no invocation")?
        .attempt_ref
        .clone();
    rig.clock
        .advance(Duration::from_millis(ATTEMPT_TIMEOUT_MS + 1_000))?;
    let stopped = rig
        .backend
        .resolve(Resolve {
            reason: ResolveReason::AttemptTimedOut,
            target: ResolveTarget::Attempt(attempt.clone()),
            next: Next::Stop {
                pending_outcome: Outcome {
                    code: OutcomeCode::DeadlineExceeded.into(),
                    ..Outcome::default()
                },
            },
        })
        .await?;
    assert!(matches!(stopped, Transition::Applied(_)), "{stopped:?}");
    rig.clock.advance(Duration::from_secs(6))?;
    Ok(Scene {
        call_id: new.call_id,
        attempt,
        responder,
    })
}

#[tokio::test]
async fn a_heartbeat_and_a_completion_of_one_attempt_answer_running_or_gone_by_the_order_they_take_the_row_in()
-> Result<(), BoxError> {
    for heartbeat_first in [true, false] {
        let rig = rig(Duration::from_secs(60)).await?;
        let scene = running(&rig).await?;
        let (gate, watcher) = holding(&rig, &scene.call_id).await?;
        let batch = vec![reporting_heartbeat_of(&scene)];
        let (heartbeat, completion) = if heartbeat_first {
            let mut heartbeat = heartbeating(&rig, batch);
            rig.until_waiting_in(&watcher, "progress_attempts", &mut heartbeat)
                .await?;
            let mut completion = completing(&rig, &scene.attempt);
            rig.until_waiting_in(&watcher, "complete_attempt", &mut completion)
                .await?;
            (heartbeat, completion)
        } else {
            let mut completion = completing(&rig, &scene.attempt);
            rig.until_waiting_in(&watcher, "complete_attempt", &mut completion)
                .await?;
            let mut heartbeat = heartbeating(&rig, batch);
            rig.until_waiting_in(&watcher, "progress_attempts", &mut heartbeat)
                .await?;
            (heartbeat, completion)
        };

        gate.client.batch_execute("ROLLBACK").await?;
        let states = done(heartbeat).await??;
        let completed = done(completion).await??;

        assert!(
            matches!(completed, Completion::Accepted { is_final: true, .. }),
            "{completed:?}"
        );
        assert_eq!(
            states,
            vec![if heartbeat_first {
                AttemptState::Running
            } else {
                AttemptState::Gone
            }],
            "the heartbeat came first: {heartbeat_first}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_cancel_and_the_deadline_of_a_running_call_leave_the_pending_outcome_of_whichever_takes_the_row_first()
-> Result<(), BoxError> {
    for cancel_first in [true, false] {
        let rig = rig(Duration::from_secs(60)).await?;
        let scene = running(&rig).await?;
        rig.clock.advance(Duration::from_secs(61))?;
        let (gate, watcher) = holding(&rig, &scene.call_id).await?;
        let deadline = Resolve {
            reason: ResolveReason::Deadline,
            target: ResolveTarget::Call(scene.call_id),
            next: Next::Final,
        };
        let (cancel, resolution) = if cancel_first {
            let mut cancel = cancelling(&rig, scene.call_id);
            rig.until_waiting_in(&watcher, "cancel_call", &mut cancel)
                .await?;
            let mut resolution = resolving(&rig, deadline);
            rig.until_waiting_in(&watcher, "resolve_call", &mut resolution)
                .await?;
            (cancel, resolution)
        } else {
            let mut resolution = resolving(&rig, deadline);
            rig.until_waiting_in(&watcher, "resolve_call", &mut resolution)
                .await?;
            let mut cancel = cancelling(&rig, scene.call_id);
            rig.until_waiting_in(&watcher, "cancel_call", &mut cancel)
                .await?;
            (cancel, resolution)
        };

        gate.client.batch_execute("ROLLBACK").await?;
        let cancelled = done(cancel).await??;
        let resolved = done(resolution).await??;

        assert!(
            matches!(cancelled, CancelResult::Stopping { .. }),
            "{cancelled:?}"
        );
        assert!(matches!(resolved, Transition::Applied(_)), "{resolved:?}");
        let record = rig
            .backend
            .call(&scene.call_id)
            .await?
            .ok_or("the call is gone")?;
        let pending: Vec<OutcomeCode> = record
            .branches
            .iter()
            .filter_map(|branch| branch.pending_outcome.as_ref())
            .map(Outcome::code)
            .collect();
        assert_eq!(
            pending,
            vec![if cancel_first {
                OutcomeCode::Cancelled
            } else {
                OutcomeCode::DeadlineExceeded
            }],
            "the first pending outcome wins, and the cancel came first: {cancel_first}"
        );
        assert_eq!(record.state, CallState::Running);
    }
    Ok(())
}

#[tokio::test]
async fn two_heartbeat_batches_naming_two_calls_in_opposite_orders_wait_for_each_other_in_no_cycle()
-> Result<(), BoxError> {
    for reporting in [false, true] {
        opposite_orders(reporting).await?;
    }
    Ok(())
}

async fn opposite_orders(reporting: bool) -> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(60)).await?;
    let one = running_claimed_as(&rig, "claim-1").await?;
    let other = running_claimed_as(&rig, "claim-other").await?;
    let (small, large) = if one.call_id.to_string() < other.call_id.to_string() {
        (one, other)
    } else {
        (other, one)
    };
    let heartbeat = if reporting {
        reporting_heartbeat_of
    } else {
        heartbeat_of
    };
    let (gate, watcher) = if reporting {
        holding(&rig, &small.call_id).await?
    } else {
        holding_attempt(&rig, &small).await?
    };
    let mut ascending = heartbeating(&rig, vec![heartbeat(&small), heartbeat(&large)]);
    rig.until_waiting_in(&watcher, "progress_attempts", &mut ascending)
        .await?;
    let descending = heartbeating(&rig, vec![heartbeat(&large), heartbeat(&small)]);
    until_waiting_count(&rig, &watcher, "progress_attempts", 2).await?;

    gate.client.batch_execute("ROLLBACK").await?;
    let first = done(ascending).await??;
    let second = done(descending).await??;

    assert_eq!(first, vec![AttemptState::Running, AttemptState::Running]);
    assert_eq!(second, vec![AttemptState::Running, AttemptState::Running]);
    Ok(())
}

async fn attempts_of(rig: &Rig, call_id: &CallId) -> Result<i64, BoxError> {
    rig.count(&format!(
        "SELECT count(*) FROM \"{}\".attempts WHERE call_id = '{call_id}'",
        rig.schema
    ))
    .await
}

#[tokio::test]
async fn a_completion_of_an_expired_call_answers_gone_without_waiting_for_the_admission_that_purges_it_whichever_comes_first()
-> Result<(), BoxError> {
    for completion_first in [true, false] {
        let rig = rig(Duration::from_secs(60)).await?;
        let responder = registration(ostrel_values::NodeId::generate())?;
        rig.backend.register(responder.clone()).await?;
        let new = call(None)?;
        rig.backend.admit(new.clone()).await?;
        rig.backend
            .dispatch(&new.call_id, to_group("default", 1)?)
            .await?;
        let claimed = rig
            .backend
            .claim_invocations(claiming(&responder, "claim-1", 1)?)
            .await?;
        let attempt = claimed
            .invocations
            .first()
            .ok_or("the claim took no invocation")?
            .attempt_ref
            .clone();
        let first = rig
            .backend
            .complete(&attempt, winning_result(), Next::Final)
            .await?;
        assert!(matches!(first, Completion::Accepted { .. }), "{first:?}");
        rig.connection()
            .await?
            .client
            .batch_execute(&format!(
                "UPDATE \"{}\".calls SET expires_at = {} WHERE call_id = '{}'",
                rig.schema,
                rig.clock.now().unix_micros() - 1,
                new.call_id
            ))
            .await?;
        let (gate, watcher) = holding(&rig, &new.call_id).await?;
        let admitting = |rig: &Rig| {
            let backend = Arc::clone(&rig.backend);
            let again = new.clone();
            tokio::spawn(async move { backend.admit(again).await })
        };
        let (replay, admitted) = if completion_first {
            let replay = completing(&rig, &attempt);
            rig.until_waiting_or_ended(&watcher, "complete_attempt", &replay)
                .await?;
            assert!(
                replay.is_finished(),
                "the completion waited for the row of an expired call"
            );
            let mut admitted = admitting(&rig);
            rig.until_waiting_in(&watcher, "admit", &mut admitted)
                .await?;
            (replay, admitted)
        } else {
            let mut admitted = admitting(&rig);
            rig.until_waiting_in(&watcher, "admit", &mut admitted)
                .await?;
            let replay = completing(&rig, &attempt);
            rig.until_waiting_or_ended(&watcher, "complete_attempt", &replay)
                .await?;
            assert!(
                replay.is_finished(),
                "the completion waited for the row of an expired call"
            );
            (replay, admitted)
        };

        let answered = done(replay).await??;
        gate.client.batch_execute("ROLLBACK").await?;
        let admitted = done(admitted).await??;

        assert_eq!(
            answered,
            Completion::Gone,
            "the completion came first: {completion_first}"
        );
        assert_eq!(admitted, crate::admission::admission_of(&new, Made::New)?);
        assert_eq!(attempts_of(&rig, &new.call_id).await?, 0);
        assert_eq!(
            state_and_outcome(&rig, &new.call_id).await?,
            (CallState::Admitted, None)
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_completion_of_an_expired_call_answers_gone_while_the_admission_that_purges_it_holds_its_row_mid_purge()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(60)).await?;
    let responder = registration(ostrel_values::NodeId::generate())?;
    rig.backend.register(responder.clone()).await?;
    let new = call(None)?;
    rig.backend.admit(new.clone()).await?;
    rig.backend
        .dispatch(&new.call_id, to_group("default", 1)?)
        .await?;
    let claimed = rig
        .backend
        .claim_invocations(claiming(&responder, "claim-1", 1)?)
        .await?;
    let attempt = claimed
        .invocations
        .first()
        .ok_or("the claim took no invocation")?
        .attempt_ref
        .clone();
    let first = rig
        .backend
        .complete(&attempt, winning_result(), Next::Final)
        .await?;
    assert!(matches!(first, Completion::Accepted { .. }), "{first:?}");
    rig.connection()
        .await?
        .client
        .batch_execute(&format!(
            "UPDATE \"{}\".calls SET expires_at = {} WHERE call_id = '{}'",
            rig.schema,
            rig.clock.now().unix_micros() - 1,
            new.call_id
        ))
        .await?;
    let gate = rig.gate().await?;
    gate.client
        .batch_execute(&format!(
            "SELECT 1 FROM \"{}\".attempts WHERE call_id = '{}' FOR UPDATE",
            rig.schema, new.call_id
        ))
        .await?;
    let watcher = rig.watcher().await?;
    let backend = Arc::clone(&rig.backend);
    let again = new.clone();
    let mut admitted = tokio::spawn(async move { backend.admit(again).await });
    rig.until_waiting_in(&watcher, "admit", &mut admitted)
        .await?;

    let replay = completing(&rig, &attempt);
    rig.until_waiting_or_ended(&watcher, "complete_attempt", &replay)
        .await?;
    assert!(
        replay.is_finished(),
        "the completion waited for a call the admission had deleted and not yet committed"
    );
    let answered = done(replay).await??;
    let rows_while_held = attempts_of(&rig, &new.call_id).await?;
    gate.client.batch_execute("ROLLBACK").await?;
    let admitted = done(admitted).await??;

    assert_eq!(answered, Completion::Gone);
    assert_eq!(
        rows_while_held, 1,
        "the purge had not reached the attempt row when the completion answered"
    );
    assert_eq!(admitted, crate::admission::admission_of(&new, Made::New)?);
    assert_eq!(attempts_of(&rig, &new.call_id).await?, 0);
    assert_eq!(
        state_and_outcome(&rig, &new.call_id).await?,
        (CallState::Admitted, None)
    );
    Ok(())
}
