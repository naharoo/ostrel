//! The expiry machinery against a real server, each contested point held open on a second connection: a claim of
//! expired entries and a sweep never wait for a row another transaction holds, an acknowledgement passes an entry a
//! transition holds, a claim sent twice at once is one claim, and a sweep that meets a claim in flight deletes what
//! the claim took and never brings it back.

use std::sync::Arc;
use std::time::Duration;

use crate::admission::{START, at, call};
use crate::contention::{Gate, Rig, done, registration, rig};
use crate::queues::{admitted, claiming, queued, to_group};
use bytes::Bytes;
use ostrel_backend::types::{
    AttemptResult, CallSelector, CancelRequest, ClaimId, DedupSpec, Expired, ExpiryId, ExpiryKind,
    ExpirySubject, Next, NodeInfo, SweepKind,
};
use ostrel_backend::{Backend, BackendError, BoxError, Clock};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_values::NodeId;
use tokio::task::JoinHandle;

const CLAIM_TTL: Duration = Duration::from_secs(30);
const CLAIM_TTL_MICROS: i64 = 30_000_000;
const PAST_THE_DISPATCH_GRACE: Duration = Duration::from_secs(6);
const PAST_THE_RESULT_RETENTION: Duration = Duration::from_secs(86_401);
const ONE_SECOND_BEFORE_THE_RESULT_EXPIRES: Duration = Duration::from_secs(86_399);
const REPLAY_WINDOW: Duration = Duration::from_secs(60);
const ONE_MICROSECOND: Duration = Duration::from_micros(1);

fn claim_id(text: &str) -> Result<ClaimId, BoxError> {
    Ok(ClaimId::try_from(text)?)
}

fn subjects(entries: &[Expired]) -> Vec<ExpirySubject> {
    entries
        .iter()
        .map(|entry| entry.subject().clone())
        .collect()
}

fn ids(entries: &[Expired]) -> Vec<ExpiryId> {
    entries.iter().map(|entry| entry.id().clone()).collect()
}

fn calls_of(entries: &[Expired]) -> Vec<CallId> {
    let mut named: Vec<CallId> = entries
        .iter()
        .filter_map(|entry| match entry.subject() {
            ExpirySubject::Call(call_id) => Some(*call_id),
            ExpirySubject::Node(_) | ExpirySubject::Branch { .. } | ExpirySubject::Attempt(_) => {
                None
            }
        })
        .collect();
    named.sort_by_key(ToString::to_string);
    named
}

fn sorted(mut calls: Vec<CallId>) -> Vec<CallId> {
    calls.sort_by_key(ToString::to_string);
    calls
}

async fn claim_dispatches(rig: &Rig, claim: &str) -> Result<Vec<Expired>, BoxError> {
    Ok(rig
        .backend
        .claim_expired(claim_id(claim)?, ExpiryKind::Dispatch, 10, CLAIM_TTL)
        .await?)
}

async fn lock_entry(gate: &Gate, rig: &Rig, kind: &str, subject: &str) -> Result<(), BoxError> {
    gate.client
        .batch_execute(&format!(
            "SELECT 1 FROM \"{}\".expiry WHERE kind = '{kind}' AND subject = '{subject}' FOR UPDATE",
            rig.schema
        ))
        .await?;
    Ok(())
}

async fn entries(rig: &Rig, kind: &str) -> Result<i64, BoxError> {
    rig.count(&format!(
        "SELECT count(*) FROM \"{}\".expiry WHERE kind = '{kind}'",
        rig.schema
    ))
    .await
}

async fn rows(rig: &Rig, table: &str) -> Result<i64, BoxError> {
    rig.count(&format!("SELECT count(*) FROM \"{}\".{table}", rig.schema))
        .await
}

/// A call that was cancelled before anything claimed it, which completes it with its result retention running.
async fn ended(rig: &Rig) -> Result<CallId, BoxError> {
    let call_id = admitted(rig).await?;
    rig.backend
        .cancel(
            CallSelector::CallId(call_id),
            CancelRequest {
                reason: "no longer wanted".to_owned(),
                by: "test".to_owned(),
            },
        )
        .await?;
    Ok(call_id)
}

#[tokio::test]
async fn a_claim_passes_an_entry_another_transaction_holds_and_takes_it_once_it_is_released() {
    let rig = rig(Duration::from_secs(5)).await.unwrap();
    let held = admitted(&rig).await.unwrap();
    let free = admitted(&rig).await.unwrap();
    rig.clock.advance(PAST_THE_DISPATCH_GRACE).unwrap();
    let gate = rig.gate().await.unwrap();
    lock_entry(&gate, &rig, "Dispatch", &held.to_string())
        .await
        .unwrap();

    let while_held = claim_dispatches(&rig, "reaper-a").await.unwrap();
    gate.client.batch_execute("ROLLBACK").await.unwrap();
    let once_released = claim_dispatches(&rig, "reaper-b").await.unwrap();

    assert_eq!(calls_of(&while_held), vec![free]);
    assert_eq!(calls_of(&once_released), vec![held]);
}

#[tokio::test]
async fn an_acknowledgement_passes_an_entry_a_transition_holds_and_that_entry_comes_due_again() {
    let rig = rig(Duration::from_secs(5)).await.unwrap();
    let held = admitted(&rig).await.unwrap();
    let free = admitted(&rig).await.unwrap();
    rig.clock.advance(PAST_THE_DISPATCH_GRACE).unwrap();
    let claimed = claim_dispatches(&rig, "reaper-a").await.unwrap();
    assert_eq!(calls_of(&claimed), sorted(vec![held, free]));
    let gate = rig.gate().await.unwrap();
    lock_entry(&gate, &rig, "Dispatch", &held.to_string())
        .await
        .unwrap();

    rig.backend
        .ack_expired(
            ExpiryKind::Dispatch,
            &claim_id("reaper-a").unwrap(),
            &ids(&claimed),
        )
        .await
        .unwrap();
    let left_while_held = entries(&rig, "Dispatch").await.unwrap();
    gate.client.batch_execute("ROLLBACK").await.unwrap();
    rig.clock.advance(CLAIM_TTL).unwrap();
    let again = claim_dispatches(&rig, "reaper-b").await.unwrap();

    assert_eq!(
        left_while_held, 1,
        "the entry the transition held was passed, the other removed"
    );
    assert_eq!(calls_of(&again), vec![held]);
}

#[tokio::test]
async fn a_claim_that_meets_a_bring_forward_in_flight_sees_the_entry_as_it_was_and_the_next_claim_takes_it()
 {
    let rig = rig(Duration::from_secs(5)).await.unwrap();
    let node = NodeInfo {
        node_id: NodeId::generate(),
        version: "1.0.0".to_owned(),
        started_at: at(START).unwrap(),
        counts: None,
        lease_ends_at: None,
    };
    rig.backend
        .node_heartbeat(&node, Duration::from_secs(15))
        .await
        .unwrap();
    rig.clock.advance(Duration::from_secs(16)).unwrap();
    let held = rig
        .backend
        .claim_expired(
            claim_id("reaper-a").unwrap(),
            ExpiryKind::NodeLease,
            10,
            CLAIM_TTL,
        )
        .await
        .unwrap();
    let gate = rig.gate().await.unwrap();
    gate.client
        .batch_execute(&format!(
            "SELECT \"{}\".node_leave('{}')",
            rig.schema, node.node_id
        ))
        .await
        .unwrap();

    let while_leaving = rig
        .backend
        .claim_expired(
            claim_id("reaper-b").unwrap(),
            ExpiryKind::NodeLease,
            10,
            CLAIM_TTL,
        )
        .await
        .unwrap();
    gate.client.batch_execute("COMMIT").await.unwrap();
    rig.backend
        .ack_expired(
            ExpiryKind::NodeLease,
            &claim_id("reaper-a").unwrap(),
            &ids(&held),
        )
        .await
        .unwrap();
    let after = rig
        .backend
        .claim_expired(
            claim_id("reaper-c").unwrap(),
            ExpiryKind::NodeLease,
            10,
            CLAIM_TTL,
        )
        .await
        .unwrap();

    assert_eq!(subjects(&held), vec![ExpirySubject::Node(node.node_id)]);
    assert_eq!(
        subjects(&while_leaving),
        Vec::new(),
        "the entry was still held, as far as any other transaction could see"
    );
    assert_eq!(
        subjects(&after),
        vec![ExpirySubject::Node(node.node_id)],
        "the leave freed the entry, so the acknowledgement of the claim that held it removed nothing"
    );
}

#[tokio::test]
async fn a_sweep_of_calls_passes_a_call_another_transaction_holds_and_takes_it_once_released() {
    let rig = rig(Duration::from_secs(5)).await.unwrap();
    let held = ended(&rig).await.unwrap();
    rig.clock.advance(PAST_THE_RESULT_RETENTION).unwrap();
    let gate = rig.gate().await.unwrap();
    crate::queues::lock_call(&gate, &rig, &held).await.unwrap();

    let while_held = rig.backend.sweep(SweepKind::Calls, 10).await.unwrap();
    let kept = rows(&rig, "calls").await.unwrap();
    gate.client.batch_execute("ROLLBACK").await.unwrap();
    let once_released = rig.backend.sweep(SweepKind::Calls, 10).await.unwrap();

    assert_eq!((while_held, kept), (0, 1));
    assert_eq!(once_released, 1);
    assert_eq!(rows(&rig, "calls").await.unwrap(), 0);
}

#[tokio::test]
async fn a_sweep_of_calls_that_meets_a_claim_in_flight_waits_for_it_and_leaves_nothing_to_come_back()
 {
    let rig = rig(Duration::from_secs(30)).await.unwrap();
    let call_id = ended(&rig).await.unwrap();
    rig.clock.advance(PAST_THE_RESULT_RETENTION).unwrap();
    let due = rig.clock.now().unix_micros();
    rig.count(&format!(
        "WITH stray AS (INSERT INTO \"{}\".expiry (kind, subject, due_at) \
         VALUES ('Dispatch', '{call_id}', {due}) RETURNING 1) SELECT count(*) FROM stray",
        rig.schema
    ))
    .await
    .unwrap();
    let gate = rig.gate().await.unwrap();
    let watcher = rig.watcher().await.unwrap();
    gate.client
        .batch_execute(&format!(
            "SELECT * FROM \"{}\".claim_expired('reaper-a', 'Dispatch', 10, {CLAIM_TTL_MICROS})",
            rig.schema
        ))
        .await
        .unwrap();
    let mut sweeping: JoinHandle<Result<u64, BackendError>> = {
        let backend = Arc::clone(&rig.backend);
        tokio::spawn(async move { backend.sweep(SweepKind::Calls, 10).await })
    };
    rig.until_waiting_in(&watcher, "sweep_calls", &mut sweeping)
        .await
        .unwrap();

    gate.client.batch_execute("COMMIT").await.unwrap();
    let swept = done(sweeping).await.unwrap().unwrap();
    rig.backend
        .ack_expired(
            ExpiryKind::Dispatch,
            &claim_id("reaper-a").unwrap(),
            &[ExpiryId::try_from(call_id.to_string()).unwrap()],
        )
        .await
        .unwrap();
    rig.clock.advance(CLAIM_TTL).unwrap();
    let afterwards = claim_dispatches(&rig, "reaper-b").await.unwrap();

    assert_eq!(swept, 1);
    assert_eq!(subjects(&afterwards), Vec::new());
    assert_eq!(entries(&rig, "Dispatch").await.unwrap(), 0);
}

#[tokio::test]
async fn a_claim_sent_again_while_the_first_is_in_flight_waits_for_it_and_answers_what_it_took() {
    let rig = rig(Duration::from_secs(30)).await.unwrap();
    let call_id = admitted(&rig).await.unwrap();
    rig.clock.advance(PAST_THE_DISPATCH_GRACE).unwrap();
    let gate = rig.gate().await.unwrap();
    let watcher = rig.watcher().await.unwrap();
    gate.client
        .batch_execute(&format!(
            "SELECT * FROM \"{}\".claim_expired('reaper-a', 'Dispatch', 10, {CLAIM_TTL_MICROS})",
            rig.schema
        ))
        .await
        .unwrap();
    let mut again: JoinHandle<Result<Vec<Expired>, BackendError>> = {
        let backend = Arc::clone(&rig.backend);
        tokio::spawn(async move {
            backend
                .claim_expired(
                    claim_id("reaper-a").unwrap(),
                    ExpiryKind::Dispatch,
                    10,
                    CLAIM_TTL,
                )
                .await
        })
    };
    rig.until_waiting_in(&watcher, "claim_expired", &mut again)
        .await
        .unwrap();

    gate.client.batch_execute("COMMIT").await.unwrap();
    let replayed = done(again).await.unwrap().unwrap();

    assert_eq!(calls_of(&replayed), vec![call_id]);
    assert_eq!(
        claim_dispatches(&rig, "reaper-b").await.unwrap(),
        Vec::new(),
        "the entry is hidden for the one hold the first claim put on it"
    );
}

#[tokio::test]
async fn a_sweep_of_dedup_passes_a_record_another_transaction_holds_and_takes_it_once_released() {
    let rig = rig(Duration::from_secs(5)).await.unwrap();
    completed(&rig, Some(DedupSpec::of("client-a", "key-1", [1; 32])))
        .await
        .unwrap();
    rig.clock.advance(PAST_THE_RESULT_RETENTION).unwrap();
    let gate = rig.gate().await.unwrap();
    gate.client
        .batch_execute(&format!(
            "SELECT 1 FROM \"{}\".dedup_records FOR UPDATE",
            rig.schema
        ))
        .await
        .unwrap();

    let while_held = rig.backend.sweep(SweepKind::Dedup, 10).await.unwrap();
    let kept = rows(&rig, "dedup_records").await.unwrap();
    gate.client.batch_execute("ROLLBACK").await.unwrap();
    let once_released = rig.backend.sweep(SweepKind::Dedup, 10).await.unwrap();

    assert_eq!((while_held, kept), (0, 1));
    assert_eq!(once_released, 1);
    assert_eq!(rows(&rig, "dedup_records").await.unwrap(), 0);
}

/// Three claims that the replay window of a minute covers, from one instant, each by a registration that took a
/// call.
async fn three_claims(rig: &Rig) -> Result<(), BoxError> {
    let responder = registration(NodeId::generate())?;
    rig.backend.register(responder.clone()).await?;
    for (number, claim) in ["claim-1", "claim-2", "claim-3"].into_iter().enumerate() {
        queued(rig, u8::try_from(number + 1)?).await?;
        rig.backend
            .claim_invocations(claiming(&responder, claim, 1)?)
            .await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_sweep_of_calls_deletes_the_claim_rows_past_the_replay_window_and_counts_calls_only() {
    let rig = rig(Duration::from_secs(5)).await.unwrap();
    three_claims(&rig).await.unwrap();
    rig.clock
        .advance(REPLAY_WINDOW.checked_sub(ONE_MICROSECOND).unwrap())
        .unwrap();

    let within = rig.backend.sweep(SweepKind::Calls, 10).await.unwrap();
    let kept = rows(&rig, "claims").await.unwrap();
    rig.clock.advance(ONE_MICROSECOND).unwrap();
    let first = rig.backend.sweep(SweepKind::Calls, 2).await.unwrap();
    let after_first = rows(&rig, "claims").await.unwrap();
    let second = rig.backend.sweep(SweepKind::Calls, 2).await.unwrap();
    let after_second = rows(&rig, "claims").await.unwrap();

    assert_eq!(
        (within, kept),
        (0, 3),
        "a claim can still be sent again at the last instant of its window"
    );
    assert_eq!(
        (first, after_first),
        (0, 1),
        "a sweep deletes at most its batch of claim rows, none of them a call"
    );
    assert_eq!((second, after_second), (0, 0));
}

#[tokio::test]
async fn a_sweep_of_results_drops_the_result_of_an_expired_call_and_a_sweep_of_calls_every_row_of_it()
 {
    let rig = rig(Duration::from_secs(5)).await.unwrap();
    let call_id = completed(&rig, None).await.unwrap();
    rig.clock
        .advance(ONE_SECOND_BEFORE_THE_RESULT_EXPIRES)
        .unwrap();
    let results_kept = rows_with_result(&rig).await.unwrap();
    let early = rig.backend.sweep(SweepKind::Results, 10).await.unwrap();
    let still_kept = rows_with_result(&rig).await.unwrap();
    rig.clock.advance(Duration::from_secs(2)).unwrap();

    let dropped = rig.backend.sweep(SweepKind::Results, 10).await.unwrap();
    let again = rig.backend.sweep(SweepKind::Results, 10).await.unwrap();
    let left_with_result = rows_with_result(&rig).await.unwrap();
    let calls_swept = rig.backend.sweep(SweepKind::Calls, 10).await.unwrap();

    assert_eq!((results_kept, early, still_kept), (1, 0, 1));
    assert_eq!((dropped, again, left_with_result), (1, 0, 0));
    assert_eq!(calls_swept, 1);
    for table in [
        "calls",
        "call_branches",
        "dispatched_attempts",
        "attempts",
        "invocations",
    ] {
        assert_eq!(
            rig.count(&format!(
                "SELECT count(*) FROM \"{}\".{table} WHERE call_id = '{call_id}'",
                rig.schema
            ))
            .await
            .unwrap(),
            0,
            "{table}"
        );
    }
    assert_eq!(
        rig.count(&format!(
            "SELECT count(*) FROM \"{}\".expiry WHERE subject LIKE '{call_id}%'",
            rig.schema
        ))
        .await
        .unwrap(),
        0,
        "every expiry entry of the call"
    );
}

/// A call that a responder completed with a result, whose retention then runs.
async fn completed(rig: &Rig, dedup: Option<DedupSpec>) -> Result<CallId, BoxError> {
    let responder = registration(NodeId::generate())?;
    rig.backend.register(responder.clone()).await?;
    let mut new = call(None)?;
    new.dedup = dedup;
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
    rig.backend
        .complete(
            &attempt,
            AttemptResult::Ok {
                result: Bytes::from_static(b"done"),
            },
            Next::Final,
        )
        .await?;
    Ok(new.call_id)
}

async fn rows_with_result(rig: &Rig) -> Result<i64, BoxError> {
    rig.count(&format!(
        "SELECT count(*) FROM \"{}\".calls WHERE result IS NOT NULL",
        rig.schema
    ))
    .await
}

#[tokio::test]
async fn a_claim_deletes_the_claim_records_whose_hold_has_lapsed_and_a_release_deletes_its_own() {
    let rig = rig(Duration::from_secs(5)).await.unwrap();
    admitted(&rig).await.unwrap();
    rig.clock.advance(PAST_THE_DISPATCH_GRACE).unwrap();
    claim_dispatches(&rig, "reaper-a").await.unwrap();
    claim_dispatches(&rig, "reaper-b").await.unwrap();
    let live = rows(&rig, "expiry_claims").await.unwrap();
    rig.clock.advance(CLAIM_TTL).unwrap();

    claim_dispatches(&rig, "reaper-c").await.unwrap();
    let after_lapse = rows(&rig, "expiry_claims").await.unwrap();
    rig.backend
        .release_expired(ExpiryKind::Dispatch, &claim_id("reaper-c").unwrap())
        .await
        .unwrap();
    let after_release = rows(&rig, "expiry_claims").await.unwrap();

    assert_eq!(
        (live, after_lapse, after_release),
        (2, 1, 0),
        "both claims live, then only the one made after the others lapsed, then none"
    );
}
