//! The admission rules that retries lean on: the cached result size limit, a dedup attach that holds no slot, and
//! an admit that is not cached when throttled.

use std::time::Duration;

use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, OutcomeCode};

use super::dedup::{admitted, attached, conflicting, idempotent, in_flight, replayed};
use super::quotas::{admit_under, rate, slots, throttled};
use super::retrying::create;
use super::samples::{RESULT_RETENTION, earlier, later, new_call};
use super::scenarios::{call_outcome, ok_result, run};
use super::{BackendFactory, ConformanceError, ConformanceFixture, conformance_start};
use crate::Backend;
use crate::types::{Admission, DedupRecordState, Next, StoredResult};

const WINDOW: Duration = Duration::from_secs(3600);
const SECOND: Duration = Duration::from_secs(1);

pub async fn f42_a_result_over_the_cache_limit_is_not_cached_but_the_call_keeps_it_for_its_retention<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for (what, payload, cached) in [
        ("a result at the limit", "12345678", true),
        ("a result over the limit", "123456789", false),
    ] {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let call = idempotent(conformance_start(), "request-a");
        let running = run(&fixture, call.clone()).await?;
        let completed_at = fixture.clock().advance(SECOND)?;
        backend
            .complete(&running.attempt(), ok_result(payload), Next::Final)
            .await?;

        assert_eq!(
            super::dedup::record(backend, &create())
                .await?
                .map(|record| record.state),
            Some(DedupRecordState::Completed { cached }),
            "{what}: the record completes, cached only within the limit"
        );
        assert_eq!(
            backend.admit(idempotent(completed_at, "request-a")).await?,
            attached(&call, DedupRecordState::Completed { cached }),
            "{what}: a duplicate attaches and learns whether the result is cached"
        );
        let stored = StoredResult {
            outcome: Some(call_outcome(
                call.call_id,
                OutcomeCode::Ok,
                Executed::Yes,
                1,
            )),
            payload: payload.as_bytes().to_vec(),
            branches: Vec::new(),
        };
        fixture.clock().set(later(conformance_start(), WINDOW))?;
        assert_eq!(
            super::dedup::record(backend, &create()).await?,
            None,
            "{what}: the record has expired with its window"
        );
        assert_eq!(
            backend.result(&call.call_id).await?,
            Some(stored),
            "{what}: the call itself keeps its result, whatever the record caches, for its result retention"
        );
        fixture.clock().set(earlier(
            later(completed_at, RESULT_RETENTION),
            Duration::from_micros(1),
        ))?;
        assert!(
            backend.result(&call.call_id).await?.is_some(),
            "{what}: the result is kept until the retention ends"
        );
        fixture.clock().set(later(completed_at, RESULT_RETENTION))?;
        assert_eq!(
            backend.result(&call.call_id).await?,
            None,
            "{what}: and gone once it has"
        );
    }
    Ok(())
}

pub async fn f93_a_dedup_attach_takes_no_concurrency_slot_and_the_slot_of_a_terminal_call_is_pruned<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut holder = idempotent(conformance_start(), "request-a");
    holder.quotas = vec![slots("per-client", "client-a", 1)];
    let running = run(&fixture, holder.clone()).await?;
    let mut duplicate = idempotent(conformance_start(), "request-a");
    duplicate.quotas = holder.quotas.clone();

    assert_eq!(
        backend.admit(duplicate.clone()).await?,
        attached(&holder, in_flight()),
        "a duplicate attaches although the concurrency key is full: the check is skipped for it"
    );
    let (_, refused) = admit_under(backend, vec![slots("per-client", "client-a", 1)]).await?;
    assert_eq!(
        refused,
        throttled("per-client", Duration::ZERO),
        "and the attach took no slot: the holder's is the only one"
    );

    backend
        .complete(&running.attempt(), ok_result("done"), Next::Final)
        .await?;
    let (next, answer) = admit_under(backend, vec![slots("per-client", "client-a", 1)]).await?;
    assert_eq!(
        answer,
        admitted(&next),
        "the slot of the terminal call was pruned by the admit that found the key full"
    );
    Ok(())
}

pub async fn f98_a_replayed_admit_consumes_no_rate_and_a_throttled_admit_is_not_cached<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let quotas = || vec![rate("tenant-rate", "acme", 1.0, 4)];
    let mut original = idempotent(conformance_start(), "request-a");
    original.quotas = quotas();
    let mut attach = idempotent(conformance_start(), "request-a");
    attach.quotas = quotas();
    let mut conflict = idempotent(conformance_start(), "request-b");
    conflict.quotas = quotas();

    assert_eq!(backend.admit(original.clone()).await?, admitted(&original));
    let attached_answer = backend.admit(attach.clone()).await?;
    assert_eq!(attached_answer, attached(&original, in_flight()));
    let conflict_answer = backend.admit(conflict.clone()).await?;
    assert_eq!(conflict_answer, conflicting(&original));
    for round in 0..2 {
        assert_eq!(
            backend.admit(original.clone()).await?,
            replayed(admitted(&original)),
            "round {round}: the call's admission replayed"
        );
        assert_eq!(
            backend.admit(attach.clone()).await?,
            replayed(attached_answer.clone()),
            "round {round}: the attach replayed"
        );
        assert_eq!(
            backend.admit(conflict.clone()).await?,
            replayed(conflict_answer.clone()),
            "round {round}: the conflict replayed"
        );
    }
    let (fourth, answer) = admit_under(backend, quotas()).await?;
    assert_eq!(
        answer,
        admitted(&fourth),
        "the replays consumed no rate: of the burst of four only three were used"
    );
    let (_, answer) = admit_under(backend, quotas()).await?;
    assert!(
        matches!(answer, Admission::Throttled { .. }),
        "and the burst is spent now: {answer:?}"
    );

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let burst = || vec![rate("tenant-rate", "acme", 1.0, 1)];
    let (first, answer) = admit_under(backend, burst()).await?;
    assert_eq!(answer, admitted(&first));
    let mut waiting = new_call(&create(), conformance_start());
    waiting.quotas = burst();
    assert_eq!(
        backend.admit(waiting.clone()).await?,
        throttled("tenant-rate", SECOND),
        "the spent rate throttles the call"
    );
    let freed_at = fixture.clock().advance(SECOND)?;
    assert_eq!(
        backend.admit(waiting.clone()).await?,
        super::samples::admission_of(&waiting, crate::types::Made::New, freed_at),
        "the throttled admit was not cached: once the rate frees, the same call id is admitted"
    );
    assert_eq!(
        backend.admit(waiting.clone()).await?,
        replayed(super::samples::admission_of(
            &waiting,
            crate::types::Made::New,
            freed_at
        )),
        "and then it replays"
    );

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut holder = new_call(&create(), conformance_start());
    holder.quotas = vec![slots("per-client", "client-a", 1)];
    let running = run(&fixture, holder.clone()).await?;
    let mut waiting = new_call(&create(), conformance_start());
    waiting.quotas = holder.quotas.clone();
    assert_eq!(
        backend.admit(waiting.clone()).await?,
        throttled("per-client", Duration::ZERO),
        "the full concurrency key throttles the call"
    );
    backend
        .complete(&running.attempt(), ok_result("done"), Next::Final)
        .await?;
    assert_eq!(
        backend.admit(waiting.clone()).await?,
        admitted(&waiting),
        "once the slot frees, the same call id is admitted"
    );
    Ok(())
}
