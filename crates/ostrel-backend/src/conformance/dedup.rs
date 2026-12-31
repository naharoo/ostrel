use crate::conformance::samples::SampleDeadline as _;
use std::future::Future;
use std::num::NonZeroU32;
use std::pin::Pin;
use std::task::Poll;
use std::time::Duration;

use ostrel_gateway_proto::identifiers::{CallId, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::OutcomeCode;
use ostrel_proto::ostrel::internal::v1::policy_snapshot::{self, idempotency::Source};
use ostrel_values::Ts;

use super::retrying::of_unclaimed;
use super::samples::{
    RESULT_RETENTION, dispatch_to, earlier, first_page, group, later, new_call, op, remade_in,
    unicast_attempt,
};
use super::scenarios::{GROUP, app_error, decided, ok_result, record_of, run};
use super::{
    BackendFactory, ConformanceError, ConformanceFixture, FaultyBackend, conformance_start,
};
use crate::types::{
    Admission, AttemptResult, CallFilter, CallSelector, CancelRequest, ClaimId, DedupRecord,
    DedupRecordState, DedupRef, DedupSpec, Made, NewCall, Next, Resolve, ResolveReason,
    ResolveTarget, SweepKind,
};
use crate::{Backend, BackendError};

pub(super) const SCOPE: &str = "user:https://issuer.example|alice";
pub(super) const KEY: &str = "order-17";
pub(super) const WINDOW: Duration = Duration::from_secs(3600);
/// How far past its time to live an adapter may keep a record or an answer from a sweep, so that a resend that
/// read an earlier clock still finds it: a command timeout twice over.
const SWEEP_MARGIN_CEILING: Duration = Duration::from_secs(300);

/// How far past the window the sweeps of dedup are read, after checking that the factory's margin is within what
/// the catalogue allows.
pub(super) fn past_the_dedup_window<F: BackendFactory>(factory: &F) -> Duration {
    let margin = factory.dedup_sweep_margin();
    assert!(
        margin <= SWEEP_MARGIN_CEILING,
        "the factory keeps dedup rows {margin:?} past their time to live, beyond the {SWEEP_MARGIN_CEILING:?} ceiling the sweep conformance reads past the window: lower the command timeout of the harness or raise the ceiling"
    );
    WINDOW + SWEEP_MARGIN_CEILING
}
const ONE_MICROSECOND: Duration = Duration::from_micros(1);

/// A cached result may not be larger than this many bytes, unless a test says otherwise.
const SMALL_LIMIT: u64 = 8;
const ROOMY_LIMIT: u64 = 1 << 20;

/// What an idempotent sample call is told by its op's policy.
#[derive(Debug, Clone, Copy)]
pub(super) struct Terms {
    pub(super) window: Duration,
    pub(super) max_cached_result_bytes: u64,
}

pub(super) const TERMS: Terms = Terms {
    window: WINDOW,
    max_cached_result_bytes: SMALL_LIMIT,
};

pub(super) fn create() -> OpId {
    op("acme.orders.v1.Orders/Create")
}

fn ship() -> OpId {
    op("acme.orders.v1.Orders/Ship")
}

/// The hash a sample request has: its bytes, padded with zeros to a digest's length.
fn request_hash(request: &str) -> [u8; 32] {
    let mut hash = [0_u8; 32];
    for (slot, byte) in hash.iter_mut().zip(request.bytes()) {
        *slot = byte;
    }
    hash
}

/// A call of `op` under `key` in `scope` asking for `request`, admitted at `at` with the policy `terms`.
#[expect(
    clippy::expect_used,
    reason = "a sample call always has a policy snapshot"
)]
pub(super) fn keyed_with(
    op: &OpId,
    at: Ts,
    (scope, key): (&str, &str),
    request: &str,
    terms: Terms,
) -> NewCall {
    let mut call = new_call(op, at);
    scope.clone_into(&mut call.record.scope);
    key.clone_into(&mut call.record.idempotency_key);
    call.record
        .policy
        .as_mut()
        .expect("a sample call always has a policy snapshot")
        .idempotency = Some(policy_snapshot::Idempotency {
        source: Some(Source::KeyHeader(true)),
        window_ms: u64::try_from(terms.window.as_millis()).unwrap_or(u64::MAX),
        scope: String::new(),
        max_cached_result_bytes: terms.max_cached_result_bytes,
    });
    let claim = DedupSpec::of(scope, key, request_hash(request));
    let mut call = remade_in(call, claim.slot());
    call.dedup = Some(claim);
    call
}

pub(super) fn idempotent(at: Ts, request: &str) -> NewCall {
    keyed_with(&create(), at, (SCOPE, KEY), request, TERMS)
}

pub(super) fn admitted(call: &NewCall) -> Admission {
    super::samples::admission_of(call, Made::New, call.admitted_at())
}

pub(super) fn attached(original: &NewCall, record_state: DedupRecordState) -> Admission {
    Admission::Attached {
        call_id: original.call_id,
        record_state,
        made: Made::New,
    }
}

pub(super) fn conflicting(original: &NewCall) -> Admission {
    Admission::Conflict {
        call_id: original.call_id,
        made: Made::New,
    }
}

pub(super) fn replayed(admission: Admission) -> Admission {
    match admission {
        Admission::Admitted {
            call_id,
            admitted_at,
            deadline,
            ..
        } => Admission::Admitted {
            call_id,
            made: Made::Replay,
            admitted_at,
            deadline,
        },
        Admission::Attached {
            call_id,
            record_state,
            ..
        } => Admission::Attached {
            call_id,
            record_state,
            made: Made::Replay,
        },
        Admission::Conflict { call_id, .. } => Admission::Conflict {
            call_id,
            made: Made::Replay,
        },
        Admission::Throttled { quota, retry_after } => Admission::Throttled { quota, retry_after },
    }
}

pub(super) fn in_flight() -> DedupRecordState {
    DedupRecordState::InFlight
}

fn completed(cached: bool) -> DedupRecordState {
    DedupRecordState::Completed { cached }
}

fn stop(code: OutcomeCode, detail_code: &str) -> Next {
    Next::Stop {
        pending_outcome: decided(code, detail_code),
    }
}

pub(super) fn cancel_request() -> CancelRequest {
    CancelRequest {
        reason: "caller gave up".to_owned(),
        by: "client-a".to_owned(),
    }
}

pub(super) async fn record<B: Backend>(
    backend: &B,
    op: &OpId,
) -> Result<Option<DedupRecord>, ConformanceError> {
    Ok(backend.dedup_record(op, SCOPE, KEY).await?)
}

/// The state of the record under the sample key, if there is one.
async fn state_of<B: Backend>(
    backend: &B,
    op: &OpId,
) -> Result<Option<DedupRecordState>, ConformanceError> {
    Ok(record(backend, op).await?.map(|record| record.state))
}

/// Every call of `op` the Backend lists, sorted.
pub(super) async fn calls_of<B: Backend>(
    backend: &B,
    op: &OpId,
) -> Result<Vec<CallId>, ConformanceError> {
    let page = first_page(NonZeroU32::MIN.saturating_add(99));
    let listed = backend
        .calls(
            CallFilter {
                op: Some(op.clone()),
                ..CallFilter::default()
            },
            page,
        )
        .await?;
    let mut call_ids: Vec<CallId> = listed.items.iter().map(|call| call.call_id).collect();
    call_ids.sort();
    Ok(call_ids)
}

pub(super) fn sorted(mut call_ids: Vec<CallId>) -> Vec<CallId> {
    call_ids.sort();
    call_ids
}

/// Polls every future in turn until all are ready, so the calls are in flight together.
pub(super) async fn concurrently<T>(futures: Vec<impl Future<Output = T>>) -> Vec<T> {
    let mut pending: Vec<Pin<Box<_>>> = futures.into_iter().map(Box::pin).collect();
    let mut done: Vec<Option<T>> = pending.iter().map(|_| None).collect();
    std::future::poll_fn(|cx| {
        for (future, slot) in pending.iter_mut().zip(done.iter_mut()) {
            if slot.is_none()
                && let Poll::Ready(value) = future.as_mut().poll(cx)
            {
                *slot = Some(value);
            }
        }
        if done.iter().all(Option::is_some) {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    })
    .await;
    done.into_iter().flatten().collect()
}

pub async fn f22_dedup_admits_a_new_call_attaches_an_equal_request_and_conflicts_with_another<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let original = idempotent(conformance_start(), "request-a");
    assert_eq!(
        record(backend, &create()).await?,
        None,
        "no record exists before the first call"
    );

    assert_eq!(
        backend.admit(original.clone()).await?,
        admitted(&original),
        "no record: a new call"
    );
    let in_flight_record = DedupRecord {
        call_id: original.call_id,
        request_hash: request_hash("request-a"),
        state: in_flight(),
        admitted_at: original.admitted_at(),
        expires_at: None,
    };
    assert_eq!(
        record(backend, &create()).await?,
        Some(in_flight_record.clone()),
        "the new call owns an IN_FLIGHT record that does not expire by time"
    );
    assert_eq!(
        record_of(backend, &original.call_id).await?.dedup,
        Some(DedupRef {
            scope_hash: DedupSpec::of(SCOPE, KEY, [0; 32]).scope_hash,
            key_hash: DedupSpec::of(SCOPE, KEY, [0; 32]).key_hash,
        }),
        "the call names its record"
    );

    fixture.clock().advance(Duration::from_secs(1))?;
    let duplicate = idempotent(fixture.backend().now().await?, "request-a");
    assert_eq!(
        backend.admit(duplicate.clone()).await?,
        attached(&original, in_flight()),
        "an IN_FLIGHT record with an equal request: the caller attaches to the original call"
    );
    assert_eq!(
        backend.call(&duplicate.call_id).await?,
        None,
        "an attach writes no call"
    );
    let rival = idempotent(fixture.backend().now().await?, "request-b");
    assert_eq!(
        backend.admit(rival.clone()).await?,
        conflicting(&original),
        "an IN_FLIGHT record with another request: a conflict that names the original call"
    );
    assert_eq!(
        backend.call(&rival.call_id).await?,
        None,
        "a conflict writes no call"
    );
    assert_eq!(
        record(backend, &create()).await?,
        Some(in_flight_record),
        "an attach and a conflict leave the record as it was"
    );

    assert_separate_records(&fixture, &original, &duplicate).await
}

/// Another scope, key and op have records of their own, and the attach and the conflict made no call.
async fn assert_separate_records<B: Backend>(
    fixture: &ConformanceFixture<B>,
    original: &NewCall,
    duplicate: &NewCall,
) -> Result<(), ConformanceError> {
    let backend = fixture.backend();
    let now = fixture.backend().now().await?;
    let other_scope = keyed_with(&create(), now, ("user:other", KEY), "request-a", TERMS);
    let other_key = keyed_with(&create(), now, (SCOPE, "order-18"), "request-a", TERMS);
    let other_op = keyed_with(&ship(), now, (SCOPE, KEY), "request-a", TERMS);
    for (what, call) in [
        ("another scope", &other_scope),
        ("another key", &other_key),
        ("another op", &other_op),
    ] {
        assert_eq!(
            backend.admit(call.clone()).await?,
            admitted(call),
            "{what} has a record of its own"
        );
    }
    assert_eq!(
        calls_of(backend, &create()).await?,
        sorted(vec![
            original.call_id,
            other_scope.call_id,
            other_key.call_id
        ]),
        "the duplicate and the rival started no call"
    );
    fixture
        .clock()
        .set(original.test_time_at(earlier(original.deadline(), ONE_MICROSECOND)))?;
    fixture.clock().advance(ONE_MICROSECOND)?;
    let due = backend
        .claim_expired(
            ClaimId::generate(),
            crate::types::ExpiryKind::CallDeadline,
            100,
            Duration::from_secs(30),
        )
        .await?;
    assert!(
        due.iter()
            .all(|expired| expired.subject()
                != &crate::types::ExpirySubject::Call(duplicate.call_id)),
        "an attach has no deadline entry of its own call"
    );
    Ok(())
}

/// The result sizes at and over a limit of [`SMALL_LIMIT`] bytes, and a declared error that fits or does not.
async fn completed_rows<F: BackendFactory>(
    factory: &F,
    what: &str,
    result: AttemptResult,
    terms: Terms,
    cached: bool,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let original = keyed_with(
        &create(),
        conformance_start(),
        (SCOPE, KEY),
        "request-a",
        terms,
    );
    let running = run(&fixture, original.clone()).await?;
    let completed_at = fixture.clock().advance(Duration::from_secs(2))?;

    backend
        .complete(&running.attempt(), result, Next::Final)
        .await?;

    assert_eq!(
        record(backend, &create()).await?,
        Some(DedupRecord {
            call_id: original.call_id,
            request_hash: request_hash("request-a"),
            state: completed(cached),
            admitted_at: original.admitted_at(),
            expires_at: Some(
                later(original.admitted_at(), terms.window)
                    .max(original.shard_time_at(completed_at))
            ),
        }),
        "{what}: the record is COMPLETED, expires at the later of the window and the completion, and is cached only within the limit"
    );
    let duplicate = keyed_with(&create(), completed_at, (SCOPE, KEY), "request-a", terms);
    assert_eq!(
        backend.admit(duplicate.clone()).await?,
        attached(&original, completed(cached)),
        "{what}: a COMPLETED record with an equal request: the caller attaches, told whether the result is cached"
    );
    assert_eq!(
        backend.call(&duplicate.call_id).await?,
        None,
        "{what}: an attach writes no call"
    );
    let rival = keyed_with(&create(), completed_at, (SCOPE, KEY), "request-b", terms);
    assert_eq!(
        backend.admit(rival).await?,
        conflicting(&original),
        "{what}: a COMPLETED record with another request: a conflict that names the original call"
    );
    assert!(
        backend.result(&original.call_id).await?.is_some(),
        "{what}: the original call keeps its outcome"
    );
    Ok(())
}

pub async fn f145_a_completed_record_attaches_with_its_cached_flag_by_the_size_of_the_result<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    completed_rows(
        factory,
        "a result at the limit",
        ok_result("12345678"),
        TERMS,
        true,
    )
    .await?;
    completed_rows(
        factory,
        "a result one byte over the limit",
        ok_result("123456789"),
        TERMS,
        false,
    )
    .await?;
    completed_rows(factory, "an empty result", ok_result(""), TERMS, true).await?;
    let roomy = Terms {
        max_cached_result_bytes: ROOMY_LIMIT,
        ..TERMS
    };
    completed_rows(
        factory,
        "a declared error within the limit",
        app_error(false),
        roomy,
        true,
    )
    .await?;
    completed_rows(
        factory,
        "a declared error over the limit",
        app_error(false),
        TERMS,
        false,
    )
    .await
}

pub async fn f24_an_expired_dedup_record_is_treated_absent<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let original = idempotent(conformance_start(), "request-a");
    let running = run(&fixture, original.clone()).await?;
    fixture.clock().advance(Duration::from_secs(2))?;
    backend
        .complete(&running.attempt(), ok_result("ok"), Next::Final)
        .await?;
    let expires_at = later(original.admitted_at(), WINDOW);

    fixture
        .clock()
        .set(original.test_time_at(earlier(expires_at, ONE_MICROSECOND)))?;
    assert_eq!(
        state_of(backend, &create()).await?,
        Some(completed(true)),
        "the record is live until its expiry"
    );
    let early = idempotent(fixture.backend().now().await?, "request-a");
    assert_eq!(
        backend.admit(early.clone()).await?,
        attached(&original, completed(true)),
        "a duplicate just before the end of the window attaches"
    );

    fixture.clock().set(original.test_time_at(expires_at))?;
    assert_eq!(
        record(backend, &create()).await?,
        None,
        "a record is absent exactly at its expiry, without a sweep"
    );
    let late = idempotent(original.test_time_at(expires_at), "request-a");
    assert_eq!(
        backend.admit(late.clone()).await?,
        admitted(&late),
        "a duplicate once the record has expired is a new call"
    );
    assert_eq!(
        record(backend, &create()).await?,
        Some(DedupRecord {
            call_id: late.call_id,
            request_hash: request_hash("request-a"),
            state: in_flight(),
            admitted_at: late.admitted_at(),
            expires_at: None,
        }),
        "the new call owns a fresh record"
    );
    assert!(
        backend.result(&original.call_id).await?.is_some(),
        "the call whose record expired keeps its result for its result retention"
    );

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let slow = idempotent(conformance_start(), "request-a");
    let running = run(&fixture, slow.clone()).await?;
    let completed_at = slow.test_time_at(later(slow.admitted_at(), WINDOW * 2));
    fixture.clock().set(completed_at)?;
    let waiting = idempotent(completed_at, "request-a");
    assert_eq!(
        backend.admit(waiting.clone()).await?,
        attached(&slow, in_flight()),
        "an IN_FLIGHT record does not expire by time, however long the call runs"
    );
    backend
        .complete(&running.attempt(), ok_result("ok"), Next::Final)
        .await?;
    assert_eq!(
        record(backend, &create()).await?,
        None,
        "a call that completes after its window leaves a record that expires at once: its expiry is the later of the window and the completion"
    );
    let after = idempotent(completed_at, "request-a");
    assert_eq!(
        backend.admit(after.clone()).await?,
        admitted(&after),
        "so a duplicate after the late completion is a new call"
    );
    Ok(())
}

/// How a sample call ends.
enum Ending {
    /// A responder's result of its claimed attempt.
    Result(AttemptResult),
    /// The lease of its claimed attempt ends.
    AttemptLost,
    /// Its queued invocation expires with the core's outcome.
    QueueExpired(OutcomeCode),
    /// The core fails it with the outcome.
    Failed(OutcomeCode),
    /// Its deadline comes while it is unclaimed.
    Deadline,
    /// It is cancelled while it is unclaimed.
    Cancelled,
}

async fn end<F: BackendFactory>(
    factory: &F,
    ending: Ending,
) -> Result<(ConformanceFixture<F::Backend>, NewCall), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = idempotent(conformance_start(), "request-a");
    match ending {
        Ending::Result(result) => {
            let running = run(&fixture, call.clone()).await?;
            backend
                .complete(&running.attempt(), result, Next::Final)
                .await?;
        }
        Ending::AttemptLost => {
            let running = run(&fixture, call.clone()).await?;
            fixture
                .clock()
                .set(later(conformance_start(), Duration::from_secs(40)))?;
            backend
                .resolve(Resolve {
                    reason: ResolveReason::AttemptLost,
                    target: ResolveTarget::Attempt(running.attempt()),
                    next: Next::Final,
                })
                .await?;
        }
        Ending::QueueExpired(code) => {
            backend.admit(call.clone()).await?;
            let unclaimed_expiry = later(call.admitted_at(), Duration::from_secs(5));
            backend
                .dispatch(&call.call_id, dispatch_to(&group(GROUP), unclaimed_expiry))
                .await?;
            fixture.clock().set(call.test_time_at(unclaimed_expiry))?;
            backend
                .resolve(Resolve {
                    reason: ResolveReason::QueueExpired {
                        outcome: decided(code, ""),
                    },
                    target: ResolveTarget::Attempt(unicast_attempt(call.call_id, 1)),
                    next: Next::Final,
                })
                .await?;
        }
        Ending::Failed(code) => {
            backend.admit(call.clone()).await?;
            backend
                .resolve(of_unclaimed(
                    ResolveReason::Fail {
                        outcome: decided(code, ""),
                    },
                    call.call_id,
                    1,
                    Next::Final,
                ))
                .await?;
        }
        Ending::Deadline => {
            backend.admit(call.clone()).await?;
            fixture.clock().set(call.test_time_at(call.deadline()))?;
            backend
                .resolve(Resolve {
                    reason: ResolveReason::Deadline,
                    target: ResolveTarget::Call(call.call_id),
                    next: Next::Final,
                })
                .await?;
        }
        Ending::Cancelled => {
            backend.admit(call.clone()).await?;
            backend
                .cancel(CallSelector::CallId(call.call_id), cancel_request())
                .await?;
        }
    }
    Ok((fixture, call))
}

fn declared_failure() -> AttemptResult {
    AttemptResult::Failed {
        detail: "handler crashed".to_owned(),
        detail_code: String::new(),
    }
}

pub async fn f138_a_final_outcome_keeps_or_releases_the_dedup_record_by_its_code<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let kept = [
        ("an OK", Ending::Result(ok_result("ok"))),
        (
            "a non-retryable declared error",
            Ending::Result(app_error(false)),
        ),
    ];
    for (what, ending) in kept {
        let declared_error = matches!(ending, Ending::Result(AttemptResult::AppError { .. }));
        let (fixture, call) = end(factory, ending).await?;
        let backend = fixture.backend();
        let expected = completed(!declared_error);
        assert_eq!(
            state_of(backend, &create()).await?,
            Some(expected),
            "{what}: the record is COMPLETED"
        );
        let duplicate = idempotent(fixture.backend().now().await?, "request-a");
        assert_eq!(
            backend.admit(duplicate).await?,
            attached(&call, expected),
            "{what}: a duplicate attaches to the finished call"
        );
    }

    let released = [
        (
            "a retryable declared error",
            Ending::Result(app_error(true)),
        ),
        ("RESPONDER_FAILED", Ending::Result(declared_failure())),
        ("RESPONDER_LOST", Ending::AttemptLost),
        (
            "NO_RESPONDERS",
            Ending::QueueExpired(OutcomeCode::NoResponders),
        ),
        ("OVERLOADED", Ending::QueueExpired(OutcomeCode::Overloaded)),
        ("UNAVAILABLE", Ending::Failed(OutcomeCode::Unavailable)),
        ("INTERNAL", Ending::Failed(OutcomeCode::Internal)),
        ("DEADLINE_EXCEEDED of an unclaimed call", Ending::Deadline),
        ("CANCELLED of an unclaimed call", Ending::Cancelled),
    ];
    for (what, ending) in released {
        let (fixture, call) = end(factory, ending).await?;
        let backend = fixture.backend();
        assert_eq!(
            record(backend, &create()).await?,
            None,
            "{what}: the record is released"
        );
        let next = idempotent(fixture.backend().now().await?, "request-a");
        assert_eq!(
            backend.admit(next.clone()).await?,
            admitted(&next),
            "{what}: a later request with the same key executes"
        );
        assert_eq!(
            record(backend, &create())
                .await?
                .map(|record| record.call_id),
            Some(next.call_id),
            "{what}: the new call owns the key"
        );
        assert_ne!(next.call_id, call.call_id, "{what}: and it is a new call");
    }
    Ok(())
}

/// A claimed call whose attempt a stop of `how` is stopping: a duplicate attaches and starts nothing.
async fn stopped_call<F: BackendFactory>(
    factory: &F,
    how: Stop,
) -> Result<(ConformanceFixture<F::Backend>, NewCall, AttemptRefOf), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut call = idempotent(conformance_start(), "request-a");
    if matches!(how, Stop::AttemptTimeout) {
        call.record.policy.iter_mut().for_each(|policy| {
            policy.attempt_timeout_ms = Some(5_000);
        });
    }
    let running = run(&fixture, call.clone()).await?;
    match how {
        Stop::Deadline => {
            fixture.clock().set(call.test_time_at(call.deadline()))?;
            backend
                .resolve(Resolve {
                    reason: ResolveReason::Deadline,
                    target: ResolveTarget::Call(call.call_id),
                    next: Next::Final,
                })
                .await?;
        }
        Stop::AttemptTimeout => {
            fixture
                .clock()
                .set(later(conformance_start(), Duration::from_secs(6)))?;
            backend
                .resolve(Resolve {
                    reason: ResolveReason::AttemptTimedOut,
                    target: ResolveTarget::Attempt(running.attempt()),
                    next: stop(OutcomeCode::DeadlineExceeded, "ATTEMPT_TIMEOUT"),
                })
                .await?;
        }
        Stop::Cancel => {
            backend
                .cancel(CallSelector::CallId(call.call_id), cancel_request())
                .await?;
        }
    }
    let attempt = running.attempt();
    Ok((fixture, call, attempt))
}

type AttemptRefOf = ostrel_gateway_proto::identifiers::AttemptRef;

#[derive(Debug, Clone, Copy)]
enum Stop {
    Deadline,
    AttemptTimeout,
    Cancel,
}

/// Checks the record of a stopping call, then ends the stop with `ending`.
async fn assert_stopping_keeps_the_record<B: Backend>(
    fixture: &ConformanceFixture<B>,
    what: &str,
    call: &NewCall,
) -> Result<(), ConformanceError> {
    let backend = fixture.backend();
    assert_eq!(
        state_of(backend, &create()).await?,
        Some(in_flight()),
        "{what}: the record stays IN_FLIGHT while the execution stops"
    );
    let duplicate = idempotent(fixture.backend().now().await?, "request-a");
    assert_eq!(
        backend.admit(duplicate.clone()).await?,
        attached(call, in_flight()),
        "{what}: a duplicate of a stopping call attaches and starts no second execution"
    );
    assert_eq!(
        backend.call(&duplicate.call_id).await?,
        None,
        "{what}: the duplicate is no call"
    );
    Ok(())
}

pub async fn f49_the_deadline_of_a_running_call_keeps_the_dedup_record_in_flight_until_it_stops<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let (fixture, call, attempt) = stopped_call(factory, Stop::Deadline).await?;
    let backend = fixture.backend();
    assert_stopping_keeps_the_record(&fixture, "a deadline", &call).await?;
    backend
        .complete(&attempt, ok_result("late"), Next::Final)
        .await?;
    assert_eq!(
        state_of(backend, &create()).await?,
        Some(completed(true)),
        "a late OK completes the record and it is cached"
    );
    let after = idempotent(fixture.backend().now().await?, "request-a");
    assert_eq!(
        backend.admit(after).await?,
        attached(&call, completed(true)),
        "a duplicate after the late OK attaches to the finished call"
    );

    let (fixture, call, attempt) = stopped_call(factory, Stop::Deadline).await?;
    let backend = fixture.backend();
    fixture
        .clock()
        .set(call.test_time_at(later(call.deadline(), Duration::from_secs(60))))?;
    backend
        .resolve(Resolve {
            reason: ResolveReason::AttemptLost,
            target: ResolveTarget::Attempt(attempt),
            next: Next::Final,
        })
        .await?;
    assert_eq!(
        record(backend, &create()).await?,
        None,
        "a stop that ends by a lost lease releases the record: the call ends DEADLINE_EXCEEDED"
    );

    let (fixture, _call, attempt) = stopped_call(factory, Stop::Deadline).await?;
    let backend = fixture.backend();
    backend
        .complete(&attempt, AttemptResult::Cancelled, Next::Final)
        .await?;
    assert_eq!(
        record(backend, &create()).await?,
        None,
        "a stop that ends by a cancel acknowledgement releases the record"
    );

    let (fixture, call, attempt) = stopped_call(factory, Stop::Cancel).await?;
    let backend = fixture.backend();
    assert_stopping_keeps_the_record(&fixture, "a cancel", &call).await?;
    backend
        .complete(&attempt, app_error(false), Next::Final)
        .await?;
    assert_eq!(
        state_of(backend, &create()).await?,
        Some(completed(false)),
        "a declared error that wins over a cancel completes the record, over a limit it is not cached"
    );
    Ok(())
}

pub async fn f79_an_attempt_timeout_keeps_the_dedup_record_in_flight_until_the_stop_completes<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let (fixture, call, attempt) = stopped_call(factory, Stop::AttemptTimeout).await?;
    let backend = fixture.backend();
    assert_stopping_keeps_the_record(&fixture, "an attempt timeout", &call).await?;
    backend
        .complete(&attempt, ok_result("late"), Next::Final)
        .await?;
    assert_eq!(
        state_of(backend, &create()).await?,
        Some(completed(true)),
        "a late OK completes the record"
    );

    let (fixture, _call, attempt) = stopped_call(factory, Stop::AttemptTimeout).await?;
    let backend = fixture.backend();
    fixture
        .clock()
        .set(later(conformance_start(), Duration::from_secs(60)))?;
    backend
        .resolve(Resolve {
            reason: ResolveReason::AttemptLost,
            target: ResolveTarget::Attempt(attempt),
            next: Next::Final,
        })
        .await?;
    assert_eq!(
        record(backend, &create()).await?,
        None,
        "a stop that ends by a lost lease releases the record"
    );
    Ok(())
}

pub async fn f139_a_completed_idempotent_call_keeps_its_result_until_its_record_expires<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let longer_than_retention = Terms {
        window: RESULT_RETENTION * 2,
        ..TERMS
    };
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = keyed_with(
        &create(),
        conformance_start(),
        (SCOPE, KEY),
        "request-a",
        longer_than_retention,
    );
    let running = run(&fixture, call.clone()).await?;
    let completed_at = fixture.clock().advance(Duration::from_secs(2))?;
    backend
        .complete(&running.attempt(), ok_result("ok"), Next::Final)
        .await?;
    let record_ends = later(call.admitted_at(), longer_than_retention.window);
    assert!(
        record_ends > later(call.shard_time_at(completed_at), RESULT_RETENTION),
        "the window outlasts the result retention in this scenario"
    );

    assert_eq!(
        record_of(backend, &call.call_id).await?.expires_at,
        Some(record_ends),
        "the call is kept until the later of its result retention and its record's expiry"
    );
    fixture
        .clock()
        .set(call.test_time_at(earlier(record_ends, ONE_MICROSECOND)))?;
    assert!(
        backend.result(&call.call_id).await?.is_some(),
        "the result is still there after the retention, while the record is live"
    );
    fixture.clock().set(call.test_time_at(record_ends))?;
    assert_eq!(
        (
            backend.result(&call.call_id).await?,
            backend.call(&call.call_id).await?
        ),
        (None, None),
        "both are gone once the record expires"
    );

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = idempotent(conformance_start(), "request-a");
    let running = run(&fixture, call.clone()).await?;
    let completed_at = fixture.clock().advance(Duration::from_secs(2))?;
    backend
        .complete(&running.attempt(), ok_result("ok"), Next::Final)
        .await?;
    assert_eq!(
        record_of(backend, &call.call_id).await?.expires_at,
        Some(later(call.shard_time_at(completed_at), RESULT_RETENTION)),
        "a window shorter than the retention leaves the retention alone"
    );
    fixture
        .clock()
        .set(call.test_time_at(later(call.admitted_at(), WINDOW * 2)))?;
    assert_eq!(
        record(backend, &create()).await?,
        None,
        "the record is gone after its window"
    );
    assert!(
        backend.result(&call.call_id).await?.is_some(),
        "the call keeps its result for its result retention"
    );
    Ok(())
}

pub async fn f140_an_admit_sent_again_with_the_same_call_id_replays_its_dedup_answer<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let original = idempotent(conformance_start(), "request-a");
    let running = run(&fixture, original.clone()).await?;
    let duplicate = idempotent(conformance_start(), "request-a");
    let rival = idempotent(conformance_start(), "request-b");
    assert_eq!(
        backend.admit(duplicate.clone()).await?,
        attached(&original, in_flight()),
        "the first send attaches"
    );
    assert_eq!(
        backend.admit(rival.clone()).await?,
        conflicting(&original),
        "the first send conflicts"
    );

    for (what, call, first) in [
        ("an attach", &duplicate, attached(&original, in_flight())),
        ("a conflict", &rival, conflicting(&original)),
    ] {
        assert_eq!(
            backend.admit(call.clone()).await?,
            replayed(first.clone()),
            "{what} sent again is a replay of the same answer"
        );
    }
    backend
        .complete(&running.attempt(), ok_result("ok"), Next::Final)
        .await?;
    assert_eq!(
        backend.admit(duplicate.clone()).await?,
        replayed(attached(&original, in_flight())),
        "a replay reports the answer the first send got, not the state the record has moved to"
    );
    assert_eq!(
        backend.admit(running.call.clone()).await?,
        replayed(admitted(&original)),
        "the admission of the call that owns the key replays too, after the call finished"
    );
    assert_eq!(
        (
            backend.call(&duplicate.call_id).await?,
            backend.call(&rival.call_id).await?
        ),
        (None, None),
        "a replay writes no call"
    );

    let reused = backend
        .admit(idempotent(conformance_start(), "request-b"))
        .await;
    assert!(
        matches!(reused, Ok(Admission::Conflict { .. })),
        "a new call id with another request is a conflict: {reused:?}"
    );
    let same_id_other_request = NewCall {
        dedup: rival.dedup,
        ..duplicate.clone()
    };
    let other_request = backend.admit(same_id_other_request).await;
    assert!(
        matches!(other_request, Err(BackendError::Conflict { .. })),
        "a call id admitted for another request is a conflict: {other_request:?}"
    );
    Ok(())
}

pub async fn f144_a_lost_answer_and_a_duplicated_admit_make_one_call<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();

    let call = idempotent(conformance_start(), "request-a");
    fixture.faults().duplicate(1);
    assert_eq!(
        backend.admit(call.clone()).await?,
        replayed(admitted(&call)),
        "an admit executed twice, as after a lost answer, reports the replay of the call it made"
    );
    assert_eq!(
        calls_of(backend, &create()).await?,
        vec![call.call_id],
        "one call"
    );
    assert_eq!(
        record(backend, &create()).await?,
        Some(DedupRecord {
            call_id: call.call_id,
            request_hash: request_hash("request-a"),
            state: in_flight(),
            admitted_at: call.admitted_at(),
            expires_at: None,
        }),
        "one record"
    );

    let duplicate = idempotent(conformance_start(), "request-a");
    fixture.faults().duplicate(1);
    assert_eq!(
        backend.admit(duplicate.clone()).await?,
        replayed(attached(&call, in_flight())),
        "an attach executed twice reports the replay of the attach"
    );

    let lost = idempotent(conformance_start(), "request-c");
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
        conflicting(&call),
        "sent again it is evaluated afresh, against the record the first call made"
    );
    Ok(())
}

pub async fn f141_parallel_admits_of_one_key_make_exactly_one_call<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    const SENDERS: usize = 50;

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let equal: Vec<NewCall> = (0..SENDERS)
        .map(|_| idempotent(conformance_start(), "request-a"))
        .collect();
    let (made, answers) = exactly_one_makes_a_call(backend, &equal, "equal requests").await?;
    for (call, answer) in equal.iter().zip(&answers) {
        if call.call_id != made.call_id {
            assert_eq!(
                answer,
                &attached(&made, in_flight()),
                "every other sender attached to the call that was made"
            );
        }
    }
    assert_eq!(
        calls_of(backend, &create()).await?,
        vec![made.call_id],
        "one call exists"
    );

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let rivals: Vec<NewCall> = (0..SENDERS)
        .map(|sender| idempotent(conformance_start(), &format!("request-{sender}")))
        .collect();
    let (made, answers) = exactly_one_makes_a_call(backend, &rivals, "different requests").await?;
    let conflicts = answers
        .iter()
        .filter(|answer| **answer == conflicting(&made))
        .count();
    assert_eq!(
        conflicts,
        SENDERS - 1,
        "every other sender conflicts with it: {answers:?}"
    );
    Ok(())
}

/// Sends `calls` together and returns the one of them that made a call, with every answer.
async fn exactly_one_makes_a_call<B: Backend>(
    backend: &FaultyBackend<B>,
    calls: &[NewCall],
    what: &str,
) -> Result<(NewCall, Vec<Admission>), ConformanceError> {
    let answers = concurrently(
        calls
            .iter()
            .map(|call| backend.admit(call.clone()))
            .collect(),
    )
    .await
    .into_iter()
    .collect::<Result<Vec<_>, _>>()?;
    let made: Vec<&NewCall> = calls
        .iter()
        .zip(&answers)
        .filter(|(_, answer)| matches!(answer, Admission::Admitted { .. }))
        .map(|(call, _)| call)
        .collect();
    assert_eq!(
        made.len(),
        1,
        "exactly one of {} {what} made a call: {answers:?}",
        calls.len()
    );
    let call = made.first().ok_or(ConformanceError::Setup {
        what: "one of the senders made a call",
    })?;
    Ok(((*call).clone(), answers))
}

pub async fn f142_admit_rejects_a_dedup_claim_its_record_does_not_back<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let sound = idempotent(conformance_start(), "request-a");

    let mut without_policy = sound.clone();
    without_policy
        .record
        .policy
        .iter_mut()
        .for_each(|policy| policy.idempotency = None);
    let mut zero_window = sound.clone();
    zero_window.record.policy.iter_mut().for_each(|policy| {
        policy
            .idempotency
            .iter_mut()
            .for_each(|idempotency| idempotency.window_ms = 0);
    });
    let mut without_key = sound;
    without_key.record.idempotency_key.clear();

    for (what, call) in [
        ("an op that is not idempotent", without_policy),
        ("a zero window", zero_window),
        ("no idempotency key in the record", without_key),
    ] {
        let rejected = backend.admit(call.clone()).await;
        assert!(
            matches!(rejected, Err(BackendError::Invalid { .. })),
            "{what} is invalid: {rejected:?}"
        );
        assert_eq!(
            (
                backend.call(&call.call_id).await?,
                record(backend, &create()).await?
            ),
            (None, None),
            "{what} stores nothing"
        );
    }
    Ok(())
}

pub async fn f143_dedup_record_reads_the_record_of_an_op_scope_and_key_and_sweep_deletes_the_expired<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let original = idempotent(conformance_start(), "request-a");
    let running = run(&fixture, original.clone()).await?;
    let other = keyed_with(
        &create(),
        conformance_start(),
        (SCOPE, "order-18"),
        "request-a",
        TERMS,
    );
    backend.admit(other.clone()).await?;
    let duplicate = idempotent(conformance_start(), "request-a");
    backend.admit(duplicate).await?;

    for (what, found) in [
        (
            "another op",
            backend.dedup_record(&ship(), SCOPE, KEY).await?,
        ),
        (
            "another scope",
            backend.dedup_record(&create(), "tenant:b", KEY).await?,
        ),
        (
            "another key",
            backend.dedup_record(&create(), SCOPE, "order-19").await?,
        ),
    ] {
        assert_eq!(found, None, "{what} has no record");
    }
    assert_eq!(
        backend
            .dedup_record(&create(), SCOPE, "order-18")
            .await?
            .map(|record| record.call_id),
        Some(other.call_id),
        "a record is found by its op, scope and key"
    );

    fixture.clock().advance(Duration::from_secs(2))?;
    backend
        .complete(&running.attempt(), ok_result("ok"), Next::Final)
        .await?;
    assert_eq!(
        backend.sweep(SweepKind::Dedup, 10).await?,
        0,
        "nothing has expired yet"
    );

    fixture
        .clock()
        .set(later(conformance_start(), past_the_dedup_window(factory)))?;
    assert_eq!(
        backend.sweep(SweepKind::Dedup, 10).await?,
        2,
        "a sweep deletes the expired COMPLETED record and the stored answer of the attach"
    );
    assert_eq!(
        backend.sweep(SweepKind::Dedup, 10).await?,
        0,
        "sweeping again deletes nothing more"
    );
    assert_eq!(
        backend
            .dedup_record(&create(), SCOPE, "order-18")
            .await?
            .map(|record| record.state),
        Some(in_flight()),
        "a sweep never deletes an IN_FLIGHT record"
    );
    Ok(())
}

/// Where a call that a duplicate meets is held without a claimed attempt.
#[derive(Debug, Clone, Copy)]
enum Held {
    Backoff,
    Waiting,
}

pub async fn f196_a_duplicate_of_a_call_in_backoff_or_waiting_for_a_responder_attaches_and_starts_nothing<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for held in [Held::Backoff, Held::Waiting] {
        a_duplicate_of_a_held_call(factory, held).await?;
    }
    Ok(())
}

async fn a_duplicate_of_a_held_call<F: BackendFactory>(
    factory: &F,
    held: Held,
) -> Result<(), ConformanceError> {
    let what = format!("{held:?}");
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = idempotent(conformance_start(), "request-a");
    match held {
        Held::Backoff => {
            let running = run(&fixture, call.clone()).await?;
            let until = later(call.admitted_at(), Duration::from_secs(60));
            backend
                .complete(&running.attempt(), app_error(true), Next::RetryAt(until))
                .await?;
        }
        Held::Waiting => {
            backend.admit(call.clone()).await?;
            let until = later(call.admitted_at(), Duration::from_secs(60));
            backend.wait_one(&call.call_id, until, None).await?;
        }
    }
    let before = record_of(backend, &call.call_id).await?.branches;
    let calls_before = calls_of(backend, &create()).await?;

    let duplicate = idempotent(backend.now().await?, "request-a");

    assert_eq!(
        backend.admit(duplicate.clone()).await?,
        attached(&call, in_flight()),
        "{what}: a duplicate of a call that waits attaches to it"
    );
    assert_eq!(
        backend.call(&duplicate.call_id).await?,
        None,
        "{what}: the duplicate is no call"
    );
    assert_eq!(
        calls_of(backend, &create()).await?,
        calls_before,
        "{what}: no call was written"
    );
    assert_eq!(
        record_of(backend, &call.call_id).await?.branches,
        before,
        "{what}: the held call is untouched: no attempt, no retry, no new state"
    );
    assert_eq!(
        state_of(backend, &create()).await?,
        Some(in_flight()),
        "{what}: the record stays IN_FLIGHT"
    );
    Ok(())
}
