use std::time::Duration;

use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, OutcomeCode};

use super::samples::{RESULT_RETENTION, later, new_call, op};
use super::scenarios::{app_error, call_outcome, ok_result, record_of, run, with_declared_error};
use super::{BackendFactory, ConformanceError, ConformanceFixture, conformance_start};
use crate::Backend;
use crate::types::{AttemptResult, CallSelector, CancelRequest, Next, StoredResult};

fn create() -> ostrel_gateway_proto::identifiers::OpId {
    op("acme.orders.v1.Orders/Create")
}

pub async fn f127_a_completed_call_keeps_its_result_for_its_result_retention<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let completions: [(&str, AttemptResult, StoredResultOf); 2] = [
        ("an OK", ok_result("done"), |call_id| StoredResult {
            outcome: Some(call_outcome(call_id, OutcomeCode::Ok, Executed::Yes, 1)),
            payload: b"done".to_vec(),
            branches: Vec::new(),
        }),
        ("a declared error", app_error(false), |call_id| {
            StoredResult {
                outcome: Some(with_declared_error(
                    call_outcome(call_id, OutcomeCode::AppError, Executed::Yes, 1),
                    false,
                )),
                payload: Vec::new(),
                branches: Vec::new(),
            }
        }),
    ];
    for (what, result, stored) in completions {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let running = run(&fixture, new_call(&create(), conformance_start())).await?;
        assert_eq!(
            backend.result(&running.call_id()).await?,
            None,
            "{what}: a running call has no result yet"
        );
        let completed_at = fixture.clock().advance(Duration::from_secs(2))?;

        backend
            .complete(&running.attempt(), result, Next::Final)
            .await?;

        assert_eq!(
            record_of(backend, &running.call_id()).await?.expires_at,
            Some(later(completed_at, RESULT_RETENTION)),
            "{what}: the call expires once it has kept its result for its result retention"
        );
        assert_eq!(
            backend.result(&running.call_id()).await?,
            Some(stored(running.call_id())),
            "{what}: the result holds the call's outcome and its response payload, if any"
        );
    }

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let cancelled = new_call(&create(), conformance_start());
    backend.admit(cancelled.clone()).await?;
    assert_eq!(
        backend.result(&cancelled.call_id).await?,
        None,
        "an admitted call has no result yet"
    );
    let cancelled_at = fixture.clock().advance(Duration::from_secs(3))?;
    backend
        .cancel(
            CallSelector::CallId(cancelled.call_id),
            CancelRequest {
                reason: "caller gave up".to_owned(),
                by: "client-a".to_owned(),
            },
        )
        .await?;
    assert_eq!(
        (
            record_of(backend, &cancelled.call_id).await?.expires_at,
            backend.result(&cancelled.call_id).await?
        ),
        (
            Some(later(cancelled_at, RESULT_RETENTION)),
            Some(StoredResult {
                outcome: Some(call_outcome(
                    cancelled.call_id,
                    OutcomeCode::Cancelled,
                    Executed::No,
                    0
                )),
                payload: Vec::new(),
                branches: Vec::new(),
            })
        ),
        "a call completed without a response keeps its outcome as its result"
    );
    assert_eq!(
        backend.result(&CallId::generate()).await?,
        None,
        "an unknown call has no result"
    );
    Ok(())
}

/// The stored result of a call, built from its id.
type StoredResultOf = fn(CallId) -> StoredResult;
