use std::time::Duration;
use crate::conformance::samples::SampleDeadline as _;

use ostrel_gateway_proto::identifiers::{CallId, OpId};
use ostrel_values::Ts;
use sha2::{Digest as _, Sha256};

use super::dedup::{
    KEY, SCOPE, TERMS, attached, calls_of, cancel_request, concurrently, conflicting, create,
    idempotent, keyed_with, record, replayed,
};
use super::samples::{RESULT_RETENTION, later, new_call, op};
use super::scenarios::{ok_result, run};
use super::{BackendFactory, ConformanceError, ConformanceFixture, conformance_start};
use crate::types::{
    Admission, AttemptResult, CallSelector, ClaimId, ExpiryKind, ExpirySubject, NewCall, Next,
    QuotaCheck, Resolve, ResolveReason, ResolveTarget, SweepKind,
};
use crate::{Backend, BackendError};

const SECOND: Duration = Duration::from_secs(1);
const MICROSECOND: Duration = Duration::from_micros(1);

fn orders() -> OpId {
    op("acme.orders.v1.Orders/Place")
}

/// `sha256(quota_name || 0x00 || key)`.
fn hashed(name: &str, key: &str) -> [u8; 32] {
    Sha256::new()
        .chain_update(name.as_bytes())
        .chain_update([0])
        .chain_update(key.as_bytes())
        .finalize()
        .into()
}

pub(super) fn rate(name: &str, key: &str, rate_per_second: f64, burst: u32) -> QuotaCheck {
    QuotaCheck::Rate {
        name: name.to_owned(),
        key_hash: hashed(name, key),
        rate_per_second,
        burst,
    }
}

pub(super) fn slots(name: &str, key: &str, max_in_flight: u32) -> QuotaCheck {
    QuotaCheck::Concurrency {
        name: name.to_owned(),
        key_hash: hashed(name, key),
        max_in_flight,
    }
}

pub(super) fn throttled(quota: &str, retry_after: Duration) -> Admission {
    Admission::Throttled {
        quota: quota.to_owned(),
        retry_after,
    }
}

fn admitted(call: &NewCall) -> Admission {
    super::dedup::admitted(call)
}

/// A new call of `op` admitted at `at` under `quotas`.
fn quoted(op: &OpId, at: Ts, quotas: Vec<QuotaCheck>) -> NewCall {
    let mut call = new_call(op, at);
    call.quotas = quotas;
    call
}

async fn now<B: Backend>(backend: &B) -> Result<Ts, ConformanceError> {
    Ok(backend.now().await?)
}

/// Admits a call under `quotas` at the Backend's time.
pub(super) async fn admit_under<B: Backend>(
    backend: &B,
    quotas: Vec<QuotaCheck>,
) -> Result<(NewCall, Admission), ConformanceError> {
    let call = quoted(&orders(), now(backend).await?, quotas);
    let answer = backend.admit(call.clone()).await?;
    Ok((call, answer))
}

/// What a sweep of the quota state deleted.
async fn swept<B: Backend>(backend: &B) -> Result<u64, ConformanceError> {
    Ok(backend.sweep(SweepKind::Quotas, 100).await?)
}

pub async fn f18_a_rate_quota_admits_exactly_its_burst_under_50_parallel_admits<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    const SENDERS: usize = 50;
    const BURST: u32 = 20;

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let quotas = || vec![rate("tenant-rate", "acme", 1.0, BURST)];
    let calls: Vec<NewCall> = (0..SENDERS)
        .map(|_| quoted(&orders(), conformance_start(), quotas()))
        .collect();

    let answers = concurrently(
        calls
            .iter()
            .map(|call| backend.admit(call.clone()))
            .collect(),
    )
    .await
    .into_iter()
    .collect::<Result<Vec<_>, _>>()?;

    let made: Vec<CallId> = calls
        .iter()
        .zip(&answers)
        .filter(|(call, answer)| **answer == admitted(call))
        .map(|(call, _)| call.call_id)
        .collect();
    assert_eq!(
        made.len(),
        usize::try_from(BURST).unwrap_or(usize::MAX),
        "exactly the burst of {SENDERS} parallel admits is admitted: {answers:?}"
    );
    for (call, answer) in calls.iter().zip(&answers) {
        if !made.contains(&call.call_id) {
            assert_eq!(
                answer,
                &throttled("tenant-rate", SECOND),
                "every other sender is throttled, told to wait one emission interval"
            );
        }
    }
    assert_eq!(
        calls_of(backend, &orders()).await?,
        super::dedup::sorted(made),
        "a throttled sender made no call"
    );
    Ok(())
}

/// How a quota-holding call of the sample op ends.
#[derive(Debug, Clone, Copy)]
enum End {
    Result,
    CancelBeforeClaim,
    DeadlineBeforeClaim,
    AttemptLost,
}

/// A call under `quotas` that is running, and one way to end it.
async fn end_call<F: BackendFactory>(
    fixture: &ConformanceFixture<F::Backend>,
    how: End,
    quotas: Vec<QuotaCheck>,
) -> Result<NewCall, ConformanceError> {
    let backend = fixture.backend();
    let call = quoted(&orders(), now(backend).await?, quotas);
    match how {
        End::Result => {
            let running = run(fixture, call.clone()).await?;
            backend
                .complete(&running.attempt(), ok_result("ok"), Next::Final)
                .await?;
        }
        End::AttemptLost => {
            let running = run(fixture, call.clone()).await?;
            fixture
                .clock()
                .set(later(now(backend).await?, Duration::from_secs(40)))?;
            backend
                .resolve(Resolve {
                    reason: ResolveReason::AttemptLost,
                    target: ResolveTarget::Attempt(running.attempt()),
                    next: Next::Final,
                })
                .await?;
        }
        End::CancelBeforeClaim => {
            backend.admit(call.clone()).await?;
            backend
                .cancel(CallSelector::CallId(call.call_id), cancel_request())
                .await?;
        }
        End::DeadlineBeforeClaim => {
            backend.admit(call.clone()).await?;
            fixture.clock().set(call.deadline())?;
            backend
                .resolve(Resolve {
                    reason: ResolveReason::Deadline,
                    target: ResolveTarget::Call(call.call_id),
                    next: Next::Final,
                })
                .await?;
        }
    }
    Ok(call)
}

pub async fn f19_a_concurrency_slot_is_released_when_its_call_is_terminal<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let at_most_two = || vec![slots("user-reports", "alice", 2)];
    for how in [
        End::Result,
        End::AttemptLost,
        End::CancelBeforeClaim,
        End::DeadlineBeforeClaim,
    ] {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let first = quoted(&orders(), conformance_start(), at_most_two());
        assert_eq!(
            backend.admit(first.clone()).await?,
            admitted(&first),
            "{how:?}: a slot is taken by an admitted call"
        );
        end_call::<F>(&fixture, how, at_most_two()).await?;
        let (third, answer) = admit_under(backend, at_most_two()).await?;
        assert_eq!(
            answer,
            admitted(&third),
            "{how:?}: the slot of the call that ended is free again"
        );
        let (_, fourth) = admit_under(backend, at_most_two()).await?;
        assert_eq!(
            fourth,
            throttled("user-reports", Duration::ZERO),
            "{how:?}: and the two calls that run hold the two slots"
        );
    }

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let at_most_one = || vec![slots("user-reports", "alice", 1)];
    let running = run(
        &fixture,
        quoted(&orders(), conformance_start(), at_most_one()),
    )
    .await?;
    let (waiting, refused) = admit_under(backend, at_most_one()).await?;
    assert_eq!(
        refused,
        throttled("user-reports", Duration::ZERO),
        "a full key throttles, with no time to wait for a slot, which a call frees whenever it ends"
    );
    assert_eq!(
        backend.call(&waiting.call_id).await?,
        None,
        "a throttled admit made no call"
    );
    backend
        .cancel(CallSelector::CallId(running.call_id()), cancel_request())
        .await?;
    let (_, still_stopping) = admit_under(backend, at_most_one()).await?;
    assert_eq!(
        still_stopping,
        throttled("user-reports", Duration::ZERO),
        "a call whose attempt is stopping is not terminal: it keeps its slot"
    );
    backend
        .complete(&running.attempt(), AttemptResult::Cancelled, Next::Final)
        .await?;
    let (freed, answer) = admit_under(backend, at_most_one()).await?;
    assert_eq!(
        answer,
        admitted(&freed),
        "the slot is free once the stopped attempt answered"
    );

    let other_user = quoted(
        &orders(),
        now(backend).await?,
        vec![slots("user-reports", "bob", 1)],
    );
    assert_eq!(
        backend.admit(other_user.clone()).await?,
        admitted(&other_user),
        "another key has slots of its own"
    );
    let other_quota = quoted(
        &orders(),
        now(backend).await?,
        vec![slots("tenant-reports", "alice", 1)],
    );
    assert_eq!(
        backend.admit(other_quota.clone()).await?,
        admitted(&other_quota),
        "another quota of the same key has slots of its own"
    );
    Ok(())
}

pub async fn f20_a_concurrency_slot_of_a_missing_or_terminal_call_is_pruned_and_never_released_by_time<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let at_most_one = || vec![slots("user-reports", "alice", 1)];

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(
        &fixture,
        quoted(&orders(), conformance_start(), at_most_one()),
    )
    .await?;
    fixture
        .clock()
        .set(later(running.call.deadline(), RESULT_RETENTION * 3))?;
    let (_, late) = admit_under(backend, at_most_one()).await?;
    assert_eq!(
        late,
        throttled("user-reports", Duration::ZERO),
        "a call may run long past its deadline while it stops: its slot is never released by time"
    );
    assert_eq!(
        swept(backend).await?,
        0,
        "a sweep prunes no slot of a call that is not terminal"
    );

    backend
        .complete(&running.attempt(), ok_result("ok"), Next::Final)
        .await?;
    assert_eq!(
        swept(backend).await?,
        1,
        "a sweep prunes the slot of a terminal call"
    );
    assert_eq!(swept(backend).await?, 0, "and only once");
    let (next, answer) = admit_under(backend, at_most_one()).await?;
    assert_eq!(answer, admitted(&next), "the slot is free");

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let finished = end_call::<F>(&fixture, End::Result, at_most_one()).await?;
    fixture
        .clock()
        .set(later(now(backend).await?, RESULT_RETENTION * 2))?;
    assert_eq!(
        backend.call(&finished.call_id).await?,
        None,
        "the finished call is missing once its retention has passed"
    );
    let (second, answer) = admit_under(backend, at_most_one()).await?;
    assert_eq!(
        answer,
        admitted(&second),
        "admit prunes the slot of a missing call at the limit, then takes it"
    );
    assert_eq!(
        swept(backend).await?,
        0,
        "the slot admit pruned is not pruned again, and the one it took is live"
    );
    let (_, third) = admit_under(backend, at_most_one()).await?;
    assert_eq!(
        third,
        throttled("user-reports", Duration::ZERO),
        "the new call holds the slot"
    );
    Ok(())
}

pub async fn f21_a_throttled_admit_writes_nothing_and_a_later_refusal_leaves_the_earlier_quotas_unconsumed<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let key = || rate("tenant-rate", "acme", 1.0, 1);
    let (first, answer) = admit_under(backend, vec![key()]).await?;
    assert_eq!(answer, admitted(&first), "the burst of one admits a call");

    let mut keyed = keyed_with(
        &create(),
        now(backend).await?,
        (SCOPE, KEY),
        "request-a",
        TERMS,
    );
    keyed.quotas = vec![key(), slots("tenant-calls", "acme", 5)];
    for attempt in 0..3 {
        assert_eq!(
            backend.admit(keyed.clone()).await?,
            throttled("tenant-rate", SECOND),
            "attempt {attempt}: a throttled admit is evaluated afresh and consumes nothing: it waits the same"
        );
    }
    assert_eq!(
        (
            backend.call(&keyed.call_id).await?,
            record(backend, &create()).await?
        ),
        (None, None),
        "a throttled admit wrote no call and no Dedup Record"
    );
    fixture.clock().set(keyed.deadline())?;
    let due = backend
        .claim_expired(
            ClaimId::generate(),
            ExpiryKind::CallDeadline,
            100,
            Duration::from_secs(30),
        )
        .await?;
    assert!(
        due.iter()
            .all(|expired| expired.subject() != &ExpirySubject::Call(keyed.call_id)),
        "a throttled admit has no deadline entry"
    );

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (_, drained) = admit_under(backend, vec![rate("tenant-rate", "acme", 1.0, 1)]).await?;
    assert!(matches!(drained, Admission::Admitted { .. }));
    let (_, refused) = admit_under(
        backend,
        vec![
            slots("tenant-calls", "acme", 1),
            rate("tenant-rate", "acme", 1.0, 1),
        ],
    )
    .await?;
    assert_eq!(
        refused,
        throttled("tenant-rate", SECOND),
        "the rate quota refuses the call"
    );
    let (free, answer) = admit_under(backend, vec![slots("tenant-calls", "acme", 1)]).await?;
    assert_eq!(
        answer,
        admitted(&free),
        "the concurrency slot the refused call named was not taken"
    );

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (holder, answer) = admit_under(backend, vec![slots("tenant-calls", "acme", 1)]).await?;
    assert_eq!(answer, admitted(&holder));
    let (_, refused) = admit_under(
        backend,
        vec![
            rate("tenant-rate", "acme", 1.0, 2),
            slots("tenant-calls", "acme", 1),
        ],
    )
    .await?;
    assert_eq!(
        refused,
        throttled("tenant-calls", Duration::ZERO),
        "the full concurrency key refuses the call"
    );
    for round in 0..2 {
        let (call, answer) =
            admit_under(backend, vec![rate("tenant-rate", "acme", 1.0, 2)]).await?;
        assert_eq!(
            answer,
            admitted(&call),
            "round {round}: the rate the refused call named was not consumed, so the burst of two is whole"
        );
    }
    let (_, third) = admit_under(backend, vec![rate("tenant-rate", "acme", 1.0, 2)]).await?;
    assert!(
        matches!(third, Admission::Throttled { .. }),
        "and the third is throttled: {third:?}"
    );
    Ok(())
}

pub async fn f23_a_dedup_attach_consumes_rate_and_not_concurrency<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let quotas = || {
        vec![
            rate("tenant-rate", "acme", 1.0, 4),
            slots("tenant-calls", "acme", 1),
        ]
    };
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut original = idempotent(conformance_start(), "request-a");
    original.quotas = quotas();
    assert_eq!(backend.admit(original.clone()).await?, admitted(&original));

    let mut duplicate = idempotent(conformance_start(), "request-a");
    duplicate.quotas = quotas();
    assert_eq!(
        backend.admit(duplicate.clone()).await?,
        attached(&original, super::dedup::in_flight()),
        "the concurrency key is full, and an attach takes no slot, so it attaches"
    );
    let mut rival = idempotent(conformance_start(), "request-b");
    rival.quotas = quotas();
    assert_eq!(
        backend.admit(rival.clone()).await?,
        conflicting(&original),
        "a conflict takes no slot either"
    );
    assert_eq!(
        backend.admit(duplicate.clone()).await?,
        replayed(attached(&original, super::dedup::in_flight())),
        "an attach sent again consumes no rate a second time"
    );

    let (call, answer) = admit_under(backend, vec![rate("tenant-rate", "acme", 1.0, 4)]).await?;
    assert_eq!(
        answer,
        admitted(&call),
        "the admit, the attach and the conflict consumed one each of the burst of four: one is left"
    );
    let mut late = idempotent(conformance_start(), "request-a");
    late.quotas = quotas();
    assert_eq!(
        backend.admit(late.clone()).await?,
        throttled("tenant-rate", SECOND),
        "rate is checked before the Dedup Record is looked up: an attach is throttled when the burst is spent"
    );
    assert_eq!(
        backend.call(&late.call_id).await?,
        None,
        "and a throttled attach is no call"
    );

    let calls_under_the_op = calls_of(backend, &create()).await?;
    assert_eq!(
        calls_under_the_op,
        vec![original.call_id],
        "only the original call exists under the op"
    );

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let room = || vec![slots("tenant-calls", "acme", 2)];
    let mut original = idempotent(conformance_start(), "request-a");
    original.quotas = room();
    assert_eq!(backend.admit(original.clone()).await?, admitted(&original));
    let mut duplicate = idempotent(conformance_start(), "request-a");
    duplicate.quotas = room();
    assert_eq!(
        backend.admit(duplicate).await?,
        attached(&original, super::dedup::in_flight())
    );
    let mut rival = idempotent(conformance_start(), "request-b");
    rival.quotas = room();
    assert_eq!(backend.admit(rival).await?, conflicting(&original));
    let (second, answer) = admit_under(backend, room()).await?;
    assert_eq!(
        answer,
        admitted(&second),
        "the attach and the conflict took no slot, so the second of the key's two is free"
    );
    let (_, third) = admit_under(backend, room()).await?;
    assert_eq!(
        third,
        throttled("tenant-calls", Duration::ZERO),
        "and the original and the second hold both"
    );
    Ok(())
}

pub async fn f199_a_keyed_call_refused_by_a_full_concurrency_key_writes_no_call_no_record_and_no_answer<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (holder, answer) = admit_under(backend, vec![slots("tenant-calls", "acme", 1)]).await?;
    assert_eq!(answer, admitted(&holder));
    let mut keyed = keyed_with(
        &create(),
        now(backend).await?,
        (SCOPE, KEY),
        "request-a",
        TERMS,
    );
    keyed.quotas = vec![
        rate("tenant-rate", "acme", 1.0, 1),
        slots("tenant-calls", "acme", 1),
    ];
    for attempt in 0..2 {
        assert_eq!(
            backend.admit(keyed.clone()).await?,
            throttled("tenant-calls", Duration::ZERO),
            "attempt {attempt}: the full key refuses the keyed call after the rate allowed it"
        );
    }
    assert_eq!(
        (
            backend.call(&keyed.call_id).await?,
            record(backend, &create()).await?
        ),
        (None, None),
        "a keyed call the slots refused wrote no call and no Dedup Record"
    );
    let (spends_the_rate, answer) =
        admit_under(backend, vec![rate("tenant-rate", "acme", 1.0, 1)]).await?;
    assert_eq!(
        answer,
        admitted(&spends_the_rate),
        "the rate the refused call named was not consumed"
    );
    keyed.quotas = Vec::new();
    assert_eq!(
        backend.admit(keyed.clone()).await?,
        admitted(&keyed),
        "no answer was kept for the refused call: its id is admitted as new, not replayed"
    );
    Ok(())
}

pub async fn f146_a_rate_quota_follows_gcra_exactly_at_the_burst_and_the_steady_rate<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let key = || vec![rate("tenant-rate", "acme", 10.0, 3)];
    let emission = Duration::from_millis(100);
    for admitted_call in 0..3 {
        let (call, answer) = admit_under(backend, key()).await?;
        assert_eq!(
            answer,
            admitted(&call),
            "call {admitted_call} of the burst of three"
        );
    }
    let (_, refused) = admit_under(backend, key()).await?;
    assert_eq!(
        refused,
        throttled("tenant-rate", emission),
        "the fourth waits one emission interval: the theoretical arrival time minus the tolerance, less now"
    );
    fixture
        .clock()
        .advance(emission.saturating_sub(MICROSECOND))?;
    let (_, refused) = admit_under(backend, key()).await?;
    assert_eq!(
        refused,
        throttled("tenant-rate", MICROSECOND),
        "one microsecond before the interval ends, one microsecond is left"
    );
    fixture.clock().advance(MICROSECOND)?;
    let (call, answer) = admit_under(backend, key()).await?;
    assert_eq!(
        answer,
        admitted(&call),
        "exactly at the boundary it is allowed"
    );
    let (_, refused) = admit_under(backend, key()).await?;
    assert_eq!(
        refused,
        throttled("tenant-rate", emission),
        "and the interval starts over"
    );

    fixture.clock().advance(Duration::from_secs(10))?;
    for restored in 0..3 {
        let (call, answer) = admit_under(backend, key()).await?;
        assert_eq!(
            answer,
            admitted(&call),
            "after a long idle the burst is whole again: call {restored}"
        );
    }
    let (_, refused) = admit_under(backend, key()).await?;
    assert_eq!(
        refused,
        throttled("tenant-rate", emission),
        "and no more than the burst"
    );

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let steady = || vec![rate("steady", "acme", 10.0, 1)];
    for step in 0..5 {
        let (call, answer) = admit_under(backend, steady()).await?;
        assert_eq!(
            answer,
            admitted(&call),
            "step {step}: one call per emission interval is the steady rate"
        );
        fixture
            .clock()
            .advance(emission.saturating_sub(MICROSECOND))?;
        let (_, refused) = admit_under(backend, steady()).await?;
        assert_eq!(
            refused,
            throttled("steady", MICROSECOND),
            "step {step}: a microsecond early"
        );
        fixture.clock().advance(MICROSECOND)?;
    }

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let thirds = || vec![rate("thirds", "acme", 3.0, 1)];
    let (call, answer) = admit_under(backend, thirds()).await?;
    assert_eq!(answer, admitted(&call));
    let (_, refused) = admit_under(backend, thirds()).await?;
    assert_eq!(
        refused,
        throttled("thirds", Duration::from_micros(333_334)),
        "an emission interval that is not a whole number of microseconds is rounded up, never down"
    );
    let (_, other_key) = admit_under(backend, vec![rate("thirds", "globex", 3.0, 1)]).await?;
    assert!(
        matches!(other_key, Admission::Admitted { .. }),
        "another key has a rate of its own"
    );
    Ok(())
}

pub async fn f147_admit_rejects_quota_terms_it_cannot_enforce<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let valid = || rate("tenant-rate", "acme", 1.0, 1);
    let unusable = [
        ("a zero rate", rate("bad", "k", 0.0, 1)),
        ("a negative rate", rate("bad", "k", -1.0, 1)),
        ("a rate that is not a number", rate("bad", "k", f64::NAN, 1)),
        ("an infinite rate", rate("bad", "k", f64::INFINITY, 1)),
        (
            "a rate finer than a microsecond",
            rate("bad", "k", 1_000_001.0, 1),
        ),
        (
            "a rate so slow its interval leaves the time range",
            rate("bad", "k", 1e-12, 1),
        ),
        ("a zero burst", rate("bad", "k", 1.0, 0)),
        ("no slots", slots("bad", "k", 0)),
    ];
    for (what, quota) in unusable {
        let call = quoted(&orders(), now(backend).await?, vec![valid(), quota]);
        let rejected = backend.admit(call.clone()).await;
        assert!(
            matches!(rejected, Err(BackendError::Invalid { .. })),
            "{what} is invalid: {rejected:?}"
        );
        assert_eq!(
            backend.call(&call.call_id).await?,
            None,
            "{what} stores no call"
        );
    }
    let repeated = quoted(&orders(), now(backend).await?, vec![valid(), valid()]);
    let rejected = backend.admit(repeated).await;
    assert!(
        matches!(rejected, Err(BackendError::Invalid { .. })),
        "a quota named twice in one call is invalid: {rejected:?}"
    );

    let (call, answer) = admit_under(backend, vec![valid()]).await?;
    assert_eq!(
        answer,
        admitted(&call),
        "the valid quota the refused calls named was never consumed"
    );
    Ok(())
}

pub async fn f148_a_lost_answer_never_consumes_a_quota_twice<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let quotas = || {
        vec![
            rate("tenant-rate", "acme", 1.0, 2),
            slots("tenant-calls", "acme", 2),
        ]
    };
    let call = quoted(&orders(), conformance_start(), quotas());
    fixture.faults().duplicate(1);
    assert_eq!(
        backend.admit(call.clone()).await?,
        replayed(admitted(&call)),
        "an admit executed twice, as after a lost answer, reports the replay of the call it made"
    );
    let (second, answer) = admit_under(backend, quotas()).await?;
    assert_eq!(
        answer,
        admitted(&second),
        "it consumed one of two rate and one of two slots, not both"
    );
    let (_, third) = admit_under(backend, quotas()).await?;
    assert!(
        matches!(third, Admission::Throttled { .. }),
        "and the quotas of the third are spent: {third:?}"
    );
    assert_eq!(
        backend.admit(call.clone()).await?,
        replayed(admitted(&call)),
        "the admission of a call whose quotas are spent now replays, it is not throttled"
    );

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let lost = quoted(
        &orders(),
        conformance_start(),
        vec![
            rate("tenant-rate", "acme", 1.0, 1),
            slots("tenant-calls", "acme", 1),
        ],
    );
    fixture.faults().make_unavailable(1);
    assert!(
        matches!(
            backend.admit(lost.clone()).await,
            Err(BackendError::NotExecuted { .. })
        ),
        "an admit refused as unavailable did not execute"
    );
    assert_eq!(
        backend.admit(lost.clone()).await?,
        admitted(&lost),
        "sent again it finds every quota unconsumed"
    );
    assert_eq!(
        calls_of(backend, &orders()).await?,
        vec![lost.call_id],
        "one call"
    );

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let at_most_two = || vec![slots("tenant-calls", "acme", 2)];
    let first = run(
        &fixture,
        quoted(&orders(), conformance_start(), at_most_two()),
    )
    .await?;
    let second = quoted(&orders(), conformance_start(), at_most_two());
    assert_eq!(backend.admit(second.clone()).await?, admitted(&second));
    fixture.faults().duplicate(1);
    backend
        .complete(&first.attempt(), ok_result("ok"), Next::Final)
        .await?;
    let (third, answer) = admit_under(backend, at_most_two()).await?;
    assert_eq!(
        answer,
        admitted(&third),
        "a terminal transition executed twice freed the slot"
    );
    let (_, fourth) = admit_under(backend, at_most_two()).await?;
    assert_eq!(
        fourth,
        throttled("tenant-calls", Duration::ZERO),
        "and freed it once: the second and third calls hold the two slots"
    );
    Ok(())
}

pub async fn f149_sweep_deletes_the_rate_state_that_cannot_throttle_any_more<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let key = || vec![rate("tenant-rate", "acme", 1.0, 1)];
    let (call, answer) = admit_under(backend, key()).await?;
    assert_eq!(answer, admitted(&call));
    assert_eq!(swept(backend).await?, 0, "nothing has expired yet");
    fixture
        .clock()
        .advance(SECOND.saturating_sub(MICROSECOND))?;
    assert_eq!(
        swept(backend).await?,
        0,
        "a rate state that still throttles is kept, to the microsecond"
    );
    let (_, refused) = admit_under(backend, key()).await?;
    assert_eq!(
        refused,
        throttled("tenant-rate", MICROSECOND),
        "and it still throttles"
    );
    fixture.clock().advance(MICROSECOND)?;
    assert_eq!(
        swept(backend).await?,
        1,
        "a sweep deletes a rate state that is as good as absent"
    );
    assert_eq!(swept(backend).await?, 0, "only once");
    let (next, answer) = admit_under(backend, key()).await?;
    assert_eq!(answer, admitted(&next), "a swept key starts afresh");
    Ok(())
}
