//! The completion of a call against a real server, each contested point held open on a second connection: the
//! call row is held by a gate, each racer is seen waiting for it in the server's activity view before the next
//! starts, and the gate is released only then. The order the racers take the row in is therefore the order they
//! were started in, and each test runs both orders.

use std::sync::Arc;
use std::time::Duration;

use crate::admission::call;
use crate::contention::{Gate, Rig, done, registration, rig};
use crate::queues::{claiming, lock_call, to_group};
use bytes::Bytes;
use ostrel_backend::types::{
    AttemptProgress, AttemptResult, AttemptState, CallSelector, CallState, CancelRequest,
    CancelResult, Completion, DispatchSpec, Next, Registration, Resolve, ResolveReason,
    ResolveTarget, SpanId, Target, Transition,
};
use ostrel_backend::{Backend, BackendError, BoxError, Clock};
use ostrel_gateway_proto::identifiers::{AttemptNumber, AttemptRef, Branch, CallId, GroupName};
use ostrel_gateway_proto::ostrel::gateway::v1::OutcomeCode;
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
    let responder = registration(ostrel_values::NodeId::generate())?;
    rig.backend.register(responder.clone()).await?;
    let mut new = call(None)?;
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
    let scene = backing_off_while_the_first_attempt_stops(&rig).await?;
    rig.backend
        .dispatch(&scene.call_id, second_attempt(&rig)?)
        .await?;
    let gate = rig.gate().await?;
    lock_call(&gate, &rig, &scene.call_id).await?;
    let watcher = rig.watcher().await?;
    let mut completion = completing(&rig, &scene.attempt);
    rig.until_waiting_in(&watcher, "complete_attempt", &mut completion)
        .await?;

    let while_held = rig
        .backend
        .claim_invocations(claiming(&scene.responder, "claim-2", 1)?)
        .await?;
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
        "the claim passes the held call over"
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

#[tokio::test]
async fn a_claim_that_meets_a_call_a_heartbeat_batch_holds_passes_it_over_and_takes_it_on_the_next_claim()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(60)).await?;
    let (first, last) = a_queued_retry_ahead_of_another_running_call(&rig).await?;
    let (gate, watcher) = holding(&rig, &last.call_id).await?;
    let backend = Arc::clone(&rig.backend);
    let batch = vec![heartbeat_of(&first), heartbeat_of(&last)];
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
async fn a_resolution_that_finds_its_call_stale_takes_no_lock_on_the_branches() -> Result<(), BoxError> {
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
