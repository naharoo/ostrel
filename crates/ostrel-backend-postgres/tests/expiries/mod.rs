//! The expiry machinery against a real server, each contested point held open on a second connection: a claim of
//! expired entries and a sweep never wait for a row another transaction holds, an acknowledgement passes an entry a
//! transition holds, a claim sent twice at once is one claim, and a sweep that meets a claim in flight deletes what
//! the claim took and never brings it back.

use std::sync::Arc;
use std::time::Duration;

use crate::admission::{START, at, call, rate, slots};
use crate::contention::{CONDITION_WITHIN, Gate, Rig, done, registration, rig};
use crate::queues::{admitted, claiming, queued, to_group};
use bytes::Bytes;
use ostrel_backend::types::{
    AttemptResult, CallSelector, CancelRequest, ClaimId, DedupSpec, Expired, ExpiryId, ExpiryKind,
    ExpirySubject, Next, NodeInfo, QuotaCheck, SweepKind, TtlError,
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
/// The command timeout the rigs of the claim-row sweeps run on.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(5);
/// The replay window and, past it, twice the command timeout: what a sweep keeps a claim row for.
const END_OF_THE_CLAIM_ROWS: Duration =
    REPLAY_WINDOW.saturating_add(COMMAND_TIMEOUT.saturating_mul(2));
const ONE_MICROSECOND: Duration = Duration::from_micros(1);
/// The deadline of the call an admit answer answers, and, past it, twice the command timeout: what a sweep keeps
/// the answer for.
const END_OF_THE_ANSWER: Duration =
    Duration::from_secs(60).saturating_add(COMMAND_TIMEOUT.saturating_mul(2));
/// The Dedup Window of the calls of the rigs, and, past it, twice the command timeout: what a sweep keeps a
/// Dedup Record for.
const END_OF_THE_RECORD: Duration =
    Duration::from_secs(600).saturating_add(COMMAND_TIMEOUT.saturating_mul(2));
const RESULT_RETENTION: Duration = Duration::from_secs(86_400);
/// The time to live of a Dedup Record and of an admit answer, and, past it, twice the command timeout: what a
/// sweep keeps them for.
const END_OF_THE_DEDUP_ROWS: Duration =
    RESULT_RETENTION.saturating_add(COMMAND_TIMEOUT.saturating_mul(2));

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

/// What `call` answers, or an error at once if it waits for a lock in `function`: the gate holds its row for ever, so
/// a call that waits has not passed it.
async fn passing<T: std::fmt::Debug + Send + 'static>(
    rig: &Rig,
    function: &str,
    call: impl Future<Output = T> + Send + 'static,
) -> Result<T, BoxError> {
    let watcher = rig.watcher().await?;
    let mut task = tokio::spawn(call);
    tokio::time::timeout(CONDITION_WITHIN, async {
        while !task.is_finished() {
            if rig.waiting_in(&watcher, function).await? > 0 {
                return Err::<T, BoxError>(
                    format!("the call to {function} waited for a row instead of passing it").into(),
                );
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        Ok((&mut task).await?)
    })
    .await?
}

async fn claim_passing(rig: &Rig, kind: ExpiryKind, claim: &str) -> Result<Vec<Expired>, BoxError> {
    let backend = Arc::clone(&rig.backend);
    let claim = claim_id(claim)?;
    Ok(passing(rig, "claim_expired", async move {
        backend.claim_expired(claim, kind, 10, CLAIM_TTL).await
    })
    .await??)
}

async fn sweep_passing(rig: &Rig, kind: SweepKind, function: &str) -> Result<u64, BoxError> {
    let backend = Arc::clone(&rig.backend);
    Ok(passing(rig, function, async move { backend.sweep(kind, 10).await }).await??)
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

/// Subjects that sort one way by their bytes and another by the common locales: the capital letter is first by bytes
/// and last by the locale, and the punctuation sorts before the letters by the locale, with `_` before `-` where the
/// bytes put `-` first.
const SUBJECTS_BY_BYTES: [&str; 4] = ["B", "a-b", "a_b", "ab"];

/// The subjects `claim_expired` answers, in the order it answers them, for a claim sent `times` times in one
/// transaction over entries of one kind that are all due at the same instant, on a table whose subject sorts by a
/// locale, as it does in a database created with one (the test servers' own default is byte order).
async fn claimed_over_tied_entries(
    rig: &Rig,
    batch: i64,
    times: usize,
) -> Result<Vec<Vec<String>>, BoxError> {
    let gate = rig.gate().await?;
    gate.client
        .batch_execute(&format!(
            "ALTER TABLE \"{}\".expiry ALTER COLUMN subject TYPE text COLLATE \"en-US-x-icu\"",
            rig.schema
        ))
        .await?;
    for subject in SUBJECTS_BY_BYTES.iter().rev() {
        gate.client
            .batch_execute(&format!(
                "INSERT INTO \"{}\".expiry (kind, subject, due_at) VALUES ('Dispatch', '{subject}', 1)",
                rig.schema
            ))
            .await?;
    }
    let mut answers = Vec::new();
    for _ in 0..times {
        let rows = gate
            .client
            .query_typed(
                &format!(
                    "SELECT r_id FROM \"{}\".claim_expired('reaper-a', 'Dispatch', {batch}, {CLAIM_TTL_MICROS}) \
                     WHERE r_tag = 'entry'",
                    rig.schema
                ),
                &[],
            )
            .await?;
        answers.push(rows.iter().map(|row| row.get::<_, String>(0)).collect());
    }
    gate.client.batch_execute("ROLLBACK").await?;
    Ok(answers)
}

#[tokio::test]
async fn a_claim_that_takes_part_of_the_entries_due_at_one_instant_takes_those_first_by_the_bytes_of_the_subject()
 {
    let rig = rig(Duration::from_secs(5)).await.unwrap();

    let answers = claimed_over_tied_entries(&rig, 1, 1).await.unwrap();

    assert_eq!(answers, vec![vec!["B".to_owned()]]);
}

#[tokio::test]
async fn a_claim_answers_the_entries_due_at_one_instant_in_the_byte_order_of_the_subject_and_so_does_its_repeat()
 {
    let rig = rig(Duration::from_secs(5)).await.unwrap();
    let in_bytes: Vec<String> = SUBJECTS_BY_BYTES.iter().map(ToString::to_string).collect();

    let answers = claimed_over_tied_entries(&rig, 10, 2).await.unwrap();

    assert_eq!(answers, vec![in_bytes.clone(), in_bytes]);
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

    let while_held = claim_passing(&rig, ExpiryKind::Dispatch, "reaper-a")
        .await
        .unwrap();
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

    let acknowledging = {
        let backend = Arc::clone(&rig.backend);
        let claim = claim_id("reaper-a").unwrap();
        let claimed = ids(&claimed);
        passing(&rig, "ack_expired", async move {
            backend
                .ack_expired(ExpiryKind::Dispatch, &claim, &claimed)
                .await
        })
    };
    acknowledging.await.unwrap().unwrap();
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
async fn a_claim_that_meets_a_bring_forward_in_flight_passes_the_due_entry_and_the_next_claim_takes_it()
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
    let held = claim_passing(&rig, ExpiryKind::NodeLease, "reaper-a")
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
    rig.clock.advance(CLAIM_TTL).unwrap();

    let while_leaving = claim_passing(&rig, ExpiryKind::NodeLease, "reaper-b")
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
    let after = claim_passing(&rig, ExpiryKind::NodeLease, "reaper-c")
        .await
        .unwrap();

    assert_eq!(subjects(&held), vec![ExpirySubject::Node(node.node_id)]);
    assert_eq!(
        subjects(&while_leaving),
        Vec::new(),
        "the entry was due again, and the leave that held it was passed"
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

    let while_held = sweep_passing(&rig, SweepKind::Calls, "sweep_calls")
        .await
        .unwrap();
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
    let left_by_the_sweep = entries(&rig, "Dispatch").await.unwrap();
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
    assert_eq!(
        left_by_the_sweep, 0,
        "the purge deleted the entry the claim took, whatever the acknowledgement does after"
    );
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
async fn a_sweep_of_dedup_keeps_a_record_and_an_answer_for_two_command_timeouts_past_their_time_to_live()
 {
    let rig = rig(COMMAND_TIMEOUT).await.unwrap();
    completed(
        &rig,
        Some(DedupSpec::of("client-a", "key-1", [1; 32])),
        "claim-1",
    )
    .await
    .unwrap();
    let mut attaching = call(None).unwrap();
    attaching.dedup = Some(DedupSpec::of("client-a", "key-1", [1; 32]));
    rig.backend.admit(attaching).await.unwrap();
    rig.clock
        .advance(END_OF_THE_ANSWER.checked_sub(ONE_MICROSECOND).unwrap())
        .unwrap();

    let answer_within = rig.backend.sweep(SweepKind::Dedup, 10).await.unwrap();
    let answer_kept = rows(&rig, "admit_answers").await.unwrap();
    rig.clock.advance(ONE_MICROSECOND).unwrap();
    let answer_past = rig.backend.sweep(SweepKind::Dedup, 10).await.unwrap();
    let record_kept = rows(&rig, "dedup_records").await.unwrap();
    rig.clock
        .advance(
            END_OF_THE_RECORD
                .checked_sub(END_OF_THE_ANSWER + ONE_MICROSECOND)
                .unwrap(),
        )
        .unwrap();
    let record_within = rig.backend.sweep(SweepKind::Dedup, 10).await.unwrap();
    let record_still_kept = rows(&rig, "dedup_records").await.unwrap();
    rig.clock.advance(ONE_MICROSECOND).unwrap();
    let record_past = rig.backend.sweep(SweepKind::Dedup, 10).await.unwrap();

    assert_eq!(
        (answer_within, answer_kept),
        (0, 1),
        "a resend whose transaction read the clock a command earlier still finds the answer"
    );
    assert_eq!(
        (answer_past, rows(&rig, "admit_answers").await.unwrap()),
        (1, 0)
    );
    assert_eq!(record_kept, 1);
    assert_eq!(
        (record_within, record_still_kept),
        (0, 1),
        "and the record the same way"
    );
    assert_eq!(
        (record_past, rows(&rig, "dedup_records").await.unwrap()),
        (1, 0)
    );
}

#[tokio::test]
async fn a_sweep_of_dedup_passes_a_record_another_transaction_holds_and_takes_it_once_released() {
    let rig = rig(Duration::from_secs(5)).await.unwrap();
    completed(
        &rig,
        Some(DedupSpec::of("client-a", "key-1", [1; 32])),
        "claim-1",
    )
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

    let while_held = sweep_passing(&rig, SweepKind::Dedup, "sweep_dedup")
        .await
        .unwrap();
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
    let rig = rig(COMMAND_TIMEOUT).await.unwrap();
    three_claims(&rig).await.unwrap();
    rig.clock
        .advance(END_OF_THE_CLAIM_ROWS.checked_sub(ONE_MICROSECOND).unwrap())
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
        "a claim can still be sent again at the last instant of its window, and a claim in flight a command timeout twice over after it"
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
    let call_id = completed(&rig, None, "claim-1").await.unwrap();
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
async fn completed(rig: &Rig, dedup: Option<DedupSpec>, claim: &str) -> Result<CallId, BoxError> {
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
        .claim_invocations(claiming(&responder, claim, 1)?)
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

#[tokio::test]
async fn a_claim_sent_again_after_its_hold_lapsed_neither_repeats_nor_releases_an_entry_it_could_not_take_afresh()
 {
    let rig = rig(Duration::from_secs(5)).await.unwrap();
    let passed = admitted(&rig).await.unwrap();
    let taken = admitted(&rig).await.unwrap();
    rig.clock.advance(PAST_THE_DISPATCH_GRACE).unwrap();
    claim_dispatches(&rig, "reaper-a").await.unwrap();
    rig.clock.advance(CLAIM_TTL).unwrap();
    let gate = rig.gate().await.unwrap();
    lock_entry(&gate, &rig, "Dispatch", &passed.to_string())
        .await
        .unwrap();

    let afresh = claim_passing(&rig, ExpiryKind::Dispatch, "reaper-a")
        .await
        .unwrap();
    let repeated = claim_passing(&rig, ExpiryKind::Dispatch, "reaper-a")
        .await
        .unwrap();
    gate.client.batch_execute("ROLLBACK").await.unwrap();
    rig.backend
        .release_expired(ExpiryKind::Dispatch, &claim_id("reaper-a").unwrap())
        .await
        .unwrap();
    let still_marked = rig
        .count(&format!(
            "SELECT count(*) FROM \"{}\".expiry WHERE kind = 'Dispatch' AND subject = '{passed}' \
             AND claim_id = 'reaper-a'",
            rig.schema
        ))
        .await
        .unwrap();

    assert_eq!(calls_of(&afresh), vec![taken]);
    assert_eq!(
        calls_of(&repeated),
        vec![taken],
        "the entry the claim could not take is held under the hold that lapsed, not under this claim"
    );
    assert_eq!(
        still_marked, 1,
        "releasing this claim leaves the entry of the hold that lapsed as it was"
    );
}

async fn lock_rows(gate: &Gate, rig: &Rig, table: &str, filter: &str) -> Result<(), BoxError> {
    gate.client
        .batch_execute(&format!(
            "SELECT 1 FROM \"{}\".{table} WHERE {filter} FOR UPDATE",
            rig.schema
        ))
        .await?;
    Ok(())
}

#[tokio::test]
async fn a_release_passes_an_entry_another_transaction_holds_and_leaves_it_held_by_the_claim() {
    let rig = rig(Duration::from_secs(5)).await.unwrap();
    let held = admitted(&rig).await.unwrap();
    rig.clock.advance(PAST_THE_DISPATCH_GRACE).unwrap();
    claim_dispatches(&rig, "reaper-a").await.unwrap();
    let gate = rig.gate().await.unwrap();
    lock_entry(&gate, &rig, "Dispatch", &held.to_string())
        .await
        .unwrap();

    let backend = Arc::clone(&rig.backend);
    let claim = claim_id("reaper-a").unwrap();
    passing(&rig, "release_expired", async move {
        backend.release_expired(ExpiryKind::Dispatch, &claim).await
    })
    .await
    .unwrap()
    .unwrap();
    let still_marked = rig
        .count(&format!(
            "SELECT count(*) FROM \"{}\".expiry WHERE kind = 'Dispatch' AND claim_id = 'reaper-a'",
            rig.schema
        ))
        .await
        .unwrap();
    gate.client.batch_execute("ROLLBACK").await.unwrap();
    let before_the_hold_ends = claim_dispatches(&rig, "reaper-b").await.unwrap();

    assert_eq!(still_marked, 1, "the entry the transition held was passed");
    assert_eq!(
        before_the_hold_ends,
        Vec::new(),
        "the entry stays hidden for the hold of the claim that was released"
    );
}

#[tokio::test]
async fn a_claim_passes_the_lapsed_record_of_another_claim_that_a_transaction_holds_and_deletes_it_once_released()
 {
    let rig = rig(Duration::from_secs(5)).await.unwrap();
    admitted(&rig).await.unwrap();
    rig.clock.advance(PAST_THE_DISPATCH_GRACE).unwrap();
    claim_dispatches(&rig, "reaper-a").await.unwrap();
    rig.clock.advance(CLAIM_TTL).unwrap();
    let gate = rig.gate().await.unwrap();
    lock_rows(&gate, &rig, "expiry_claims", "claim_id = 'reaper-a'")
        .await
        .unwrap();
    let records_of_a = format!(
        "SELECT count(*) FROM \"{}\".expiry_claims WHERE claim_id = 'reaper-a'",
        rig.schema
    );

    claim_passing(&rig, ExpiryKind::Dispatch, "reaper-b")
        .await
        .unwrap();
    let kept = rig.count(&records_of_a).await.unwrap();
    gate.client.batch_execute("ROLLBACK").await.unwrap();
    claim_dispatches(&rig, "reaper-c").await.unwrap();

    assert_eq!(kept, 1, "the record a transaction held was passed");
    assert_eq!(rig.count(&records_of_a).await.unwrap(), 0);
}

#[tokio::test]
async fn a_sweep_of_results_passes_a_call_another_transaction_holds_and_takes_it_once_released() {
    let rig = rig(Duration::from_secs(5)).await.unwrap();
    let held = ended(&rig).await.unwrap();
    rig.clock.advance(PAST_THE_RESULT_RETENTION).unwrap();
    let gate = rig.gate().await.unwrap();
    crate::queues::lock_call(&gate, &rig, &held).await.unwrap();

    let while_held = sweep_passing(&rig, SweepKind::Results, "sweep_results")
        .await
        .unwrap();
    gate.client.batch_execute("ROLLBACK").await.unwrap();
    let once_released = rig.backend.sweep(SweepKind::Results, 10).await.unwrap();

    assert_eq!((while_held, once_released), (0, 1));
}

#[tokio::test]
async fn a_sweep_of_dedup_passes_an_answer_another_transaction_holds_and_takes_it_once_released() {
    let rig = rig(Duration::from_secs(5)).await.unwrap();
    completed(
        &rig,
        Some(DedupSpec::of("client-a", "key-1", [1; 32])),
        "claim-1",
    )
    .await
    .unwrap();
    let mut attaching = call(None).unwrap();
    attaching.dedup = Some(DedupSpec::of("client-a", "key-1", [1; 32]));
    rig.backend.admit(attaching).await.unwrap();
    rig.clock.advance(PAST_THE_RESULT_RETENTION).unwrap();
    let gate = rig.gate().await.unwrap();
    lock_rows(&gate, &rig, "admit_answers", "true")
        .await
        .unwrap();

    let while_held = sweep_passing(&rig, SweepKind::Dedup, "sweep_dedup")
        .await
        .unwrap();
    let kept = rows(&rig, "admit_answers").await.unwrap();
    gate.client.batch_execute("ROLLBACK").await.unwrap();
    let once_released = rig.backend.sweep(SweepKind::Dedup, 10).await.unwrap();

    assert_eq!(
        (while_held, kept),
        (1, 1),
        "the expired record was deleted and the answer a transaction held was passed"
    );
    assert_eq!(once_released, 1);
    assert_eq!(rows(&rig, "admit_answers").await.unwrap(), 0);
}

#[tokio::test]
async fn a_sweep_of_dedup_passes_the_in_flight_record_of_a_gone_call_another_transaction_holds_and_takes_it_once_released()
 {
    let rig = rig(Duration::from_secs(5)).await.unwrap();
    let mut keyed = call(None).unwrap();
    keyed.dedup = Some(DedupSpec::of("client-a", "lost", [1; 32]));
    rig.backend.admit(keyed.clone()).await.unwrap();
    rig.backend.lose_call(&keyed.call_id).await.unwrap();
    let gate = rig.gate().await.unwrap();
    lock_rows(&gate, &rig, "dedup_records", "state = 'IN_FLIGHT'")
        .await
        .unwrap();

    let while_held = sweep_passing(&rig, SweepKind::Dedup, "sweep_dedup")
        .await
        .unwrap();
    let kept = rows(&rig, "dedup_records").await.unwrap();
    gate.client.batch_execute("ROLLBACK").await.unwrap();
    let once_released = rig.backend.sweep(SweepKind::Dedup, 10).await.unwrap();

    assert_eq!((while_held, kept), (0, 1));
    assert_eq!(once_released, 1);
    assert_eq!(rows(&rig, "dedup_records").await.unwrap(), 0);
}

/// A call that took the quotas and was cancelled, a second later.
async fn cancelled_with(rig: &Rig, quotas: Vec<QuotaCheck>) -> Result<(), BoxError> {
    let mut new = call(None)?;
    new.quotas = quotas;
    rig.backend.admit(new.clone()).await?;
    rig.backend
        .cancel(
            CallSelector::CallId(new.call_id),
            CancelRequest {
                reason: "no longer wanted".to_owned(),
                by: "test".to_owned(),
            },
        )
        .await?;
    rig.clock.advance(Duration::from_secs(2))?;
    Ok(())
}

#[tokio::test]
async fn a_sweep_of_quotas_passes_a_rate_state_another_transaction_holds_and_takes_it_once_released()
 {
    let rig = rig(Duration::from_secs(5)).await.unwrap();
    cancelled_with(&rig, vec![rate("rate-a")]).await.unwrap();
    let gate = rig.gate().await.unwrap();
    lock_rows(&gate, &rig, "quota_rates", "true").await.unwrap();

    let while_held = sweep_passing(&rig, SweepKind::Quotas, "sweep_quotas")
        .await
        .unwrap();
    let kept = rows(&rig, "quota_rates").await.unwrap();
    gate.client.batch_execute("ROLLBACK").await.unwrap();
    let once_released = rig.backend.sweep(SweepKind::Quotas, 10).await.unwrap();

    assert_eq!((while_held, kept), (0, 1));
    assert_eq!(once_released, 1);
    assert_eq!(rows(&rig, "quota_rates").await.unwrap(), 0);
}

#[tokio::test]
async fn a_sweep_of_quotas_passes_a_slot_another_transaction_holds_and_takes_it_once_released() {
    let rig = rig(Duration::from_secs(5)).await.unwrap();
    cancelled_with(&rig, vec![slots("slots", 10)])
        .await
        .unwrap();
    let gate = rig.gate().await.unwrap();
    lock_rows(&gate, &rig, "quota_slots", "true").await.unwrap();

    let while_held = sweep_passing(&rig, SweepKind::Quotas, "sweep_quotas")
        .await
        .unwrap();
    let kept = rows(&rig, "quota_slots").await.unwrap();
    gate.client.batch_execute("ROLLBACK").await.unwrap();
    let once_released = rig.backend.sweep(SweepKind::Quotas, 10).await.unwrap();

    assert_eq!((while_held, kept), (0, 1));
    assert_eq!(once_released, 1);
    assert_eq!(rows(&rig, "quota_slots").await.unwrap(), 0);
}

#[tokio::test]
async fn a_sweep_of_calls_passes_the_claim_rows_another_transaction_holds_and_deletes_them_once_released()
 {
    let rig = rig(COMMAND_TIMEOUT).await.unwrap();
    three_claims(&rig).await.unwrap();
    rig.clock.advance(END_OF_THE_CLAIM_ROWS).unwrap();
    let gate = rig.gate().await.unwrap();
    lock_rows(&gate, &rig, "claims", "true").await.unwrap();

    let while_held = sweep_passing(&rig, SweepKind::Calls, "sweep_calls")
        .await
        .unwrap();
    let kept = rows(&rig, "claims").await.unwrap();
    gate.client.batch_execute("ROLLBACK").await.unwrap();
    rig.backend.sweep(SweepKind::Calls, 10).await.unwrap();

    assert_eq!((while_held, kept), (0, 3));
    assert_eq!(rows(&rig, "claims").await.unwrap(), 0);
}

#[tokio::test]
async fn a_sweep_of_dedup_deletes_no_more_than_its_batch_across_the_records_the_answers_and_the_calls_gone()
 {
    let rig = rig(Duration::from_secs(5)).await.unwrap();
    for number in 1..=2_u8 {
        completed(
            &rig,
            Some(DedupSpec::of(
                "client-a",
                &format!("done-{number}"),
                [number; 32],
            )),
            &format!("claim-{number}"),
        )
        .await
        .unwrap();
    }
    for _ in 0..2 {
        let mut attaching = call(None).unwrap();
        attaching.dedup = Some(DedupSpec::of("client-a", "done-1", [1; 32]));
        rig.backend.admit(attaching).await.unwrap();
    }
    for number in 1..=3_u8 {
        let mut keyed = call(None).unwrap();
        keyed.dedup = Some(DedupSpec::of(
            "client-a",
            &format!("lost-{number}"),
            [number; 32],
        ));
        rig.backend.admit(keyed.clone()).await.unwrap();
        rig.backend.lose_call(&keyed.call_id).await.unwrap();
    }
    rig.clock.advance(PAST_THE_RESULT_RETENTION).unwrap();

    let first = rig.backend.sweep(SweepKind::Dedup, 3).await.unwrap();
    let second = rig.backend.sweep(SweepKind::Dedup, 3).await.unwrap();
    let third = rig.backend.sweep(SweepKind::Dedup, 3).await.unwrap();
    let fourth = rig.backend.sweep(SweepKind::Dedup, 3).await.unwrap();

    assert_eq!(
        (first, second, third, fourth),
        (3, 3, 1, 0),
        "the two expired records and one answer, then the other answer and two records of calls that are gone, then the last"
    );
    assert_eq!(rows(&rig, "dedup_records").await.unwrap(), 0);
    assert_eq!(rows(&rig, "admit_answers").await.unwrap(), 0);
}

#[tokio::test]
async fn a_sweep_of_quotas_deletes_no_more_than_its_batch_across_the_rates_and_the_slots() {
    let rig = rig(Duration::from_secs(5)).await.unwrap();
    let mut first = call(None).unwrap();
    first.quotas = vec![rate("rate-a"), rate("rate-b"), slots("slots", 10)];
    let mut second = call(None).unwrap();
    second.quotas = vec![slots("slots", 10)];
    let mut third = call(None).unwrap();
    third.quotas = vec![slots("slots", 10)];
    for call in [&first, &second, &third] {
        rig.backend.admit(call.clone()).await.unwrap();
    }
    for call in [&first, &second, &third] {
        rig.backend
            .cancel(
                CallSelector::CallId(call.call_id),
                CancelRequest {
                    reason: "no longer wanted".to_owned(),
                    by: "test".to_owned(),
                },
            )
            .await
            .unwrap();
    }
    rig.clock.advance(Duration::from_secs(2)).unwrap();

    let swept = [
        rig.backend.sweep(SweepKind::Quotas, 3).await.unwrap(),
        rig.backend.sweep(SweepKind::Quotas, 3).await.unwrap(),
        rig.backend.sweep(SweepKind::Quotas, 3).await.unwrap(),
    ];

    assert_eq!(
        swept,
        [3, 2, 0],
        "the two rate states that cannot throttle and one slot of a call that ended, then the other two slots"
    );
    assert_eq!(rows(&rig, "quota_slots").await.unwrap(), 0);
    assert_eq!(rows(&rig, "quota_rates").await.unwrap(), 0);
}

fn assert_invalid<T: std::fmt::Debug>(answer: &Result<T, BackendError>, expected: &str) {
    assert!(
        matches!(answer, Err(BackendError::Invalid { detail }) if detail == expected),
        "{answer:?} is not Invalid with {expected:?}"
    );
}

#[tokio::test]
async fn a_claim_of_no_entries_a_sweep_of_no_records_and_a_hold_beyond_the_time_range_are_invalid_and_write_nothing()
 {
    let rig = rig(Duration::from_secs(5)).await.unwrap();
    admitted(&rig).await.unwrap();
    rig.clock.advance(PAST_THE_DISPATCH_GRACE).unwrap();
    let beyond =
        Duration::from_micros(ostrel_backend::types::MAX_BACKEND_TIME_MICROS.unsigned_abs());

    let none = rig
        .backend
        .claim_expired(
            claim_id("reaper-a").unwrap(),
            ExpiryKind::Dispatch,
            0,
            CLAIM_TTL,
        )
        .await;
    let too_long = rig
        .backend
        .claim_expired(
            claim_id("reaper-b").unwrap(),
            ExpiryKind::Dispatch,
            10,
            beyond,
        )
        .await;
    let mut sweeps = Vec::new();
    for kind in [
        SweepKind::Calls,
        SweepKind::Results,
        SweepKind::Dedup,
        SweepKind::Quotas,
    ] {
        sweeps.push(rig.backend.sweep(kind, 0).await);
    }

    assert_invalid(
        &none,
        "a claim of expired entries needs a batch of at least one",
    );
    assert_invalid(
        &too_long,
        &TtlError::EndsBeyondRange {
            from: rig.clock.now(),
            ttl: beyond,
        }
        .to_string(),
    );
    for swept in sweeps {
        assert_invalid(&swept, "a sweep needs a batch of at least one");
    }
    assert_eq!(rows(&rig, "expiry_claims").await.unwrap(), 0);
    assert_eq!(entries(&rig, "Dispatch").await.unwrap(), 1);
}
