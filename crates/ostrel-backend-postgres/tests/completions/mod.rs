//! What a completion leaves behind in the rows of the call and of its Dedup Record.

use std::time::Duration;

use crate::admission::{START, call};
use crate::contention::{registration, rig};
use crate::queues::{claiming, to_group};
use bytes::Bytes;
use ostrel_backend::types::{AttemptResult, DedupSpec, Next};
use ostrel_backend::{Backend, BoxError};
use ostrel_values::NodeId;

const RETENTION_MS: u64 = 1_000;
const WINDOW_MICROS: i64 = 600_000_000;

#[tokio::test]
async fn a_call_that_completes_a_dedup_record_is_kept_as_long_as_the_record_when_its_retention_is_shorter()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let responder = registration(NodeId::generate())?;
    rig.backend.register(responder.clone()).await?;
    let mut new = call(None)?;
    let policy = new
        .record
        .policy
        .as_mut()
        .ok_or("a sample call has a policy")?;
    policy.result_retention_ms = RETENTION_MS;
    new.dedup = Some(DedupSpec {
        scope_hash: [1; 32],
        key_hash: [2; 32],
        request_hash: [3; 32],
    });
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

    let record = rig
        .backend
        .call(&new.call_id)
        .await?
        .ok_or("the call is gone")?;
    assert_eq!(
        record.expires_at.map(|at| at.unix_micros()),
        Some(START + WINDOW_MICROS),
        "the call outlives its retention of {RETENTION_MS} ms until its record expires"
    );
    Ok(())
}

#[tokio::test]
async fn a_call_whose_retention_is_longer_than_the_dedup_window_is_kept_for_its_retention()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let responder = registration(NodeId::generate())?;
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

    rig.backend
        .complete(
            &attempt,
            AttemptResult::Ok {
                result: Bytes::from_static(b"done"),
            },
            Next::Final,
        )
        .await?;

    let record = rig
        .backend
        .call(&new.call_id)
        .await?
        .ok_or("the call is gone")?;
    assert_eq!(
        record.expires_at.map(|at| at.unix_micros()),
        Some(START + 86_400_000_000)
    );
    Ok(())
}
