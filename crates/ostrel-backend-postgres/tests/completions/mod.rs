//! What a completion leaves behind in the rows of the call and of its Dedup Record.

use std::time::Duration;

use crate::admission::{START, call};
use crate::contention::{Rig, registration, rig};
use crate::queues::{claiming, to_group};
use bytes::Bytes;
use ostrel_backend::types::{AttemptResult, DedupSpec, Next};
use ostrel_backend::{Backend, BoxError};
use ostrel_gateway_proto::identifiers::{AttemptRef, CallId};
use ostrel_values::{NodeId, Ts};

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
        record.expires_at.map(Ts::unix_micros),
        Some(START + WINDOW_MICROS),
        "the call outlives its retention of {RETENTION_MS} ms until its record expires"
    );
    Ok(())
}

const DAY_MICROS: i64 = 86_400_000_000;

/// A dispatched call with a Dedup Record whose result is kept `retention_ms`, its first attempt claimed.
async fn claimed_with_a_record(
    rig: &Rig,
    retention_ms: u64,
) -> Result<(CallId, AttemptRef), BoxError> {
    let responder = registration(NodeId::generate())?;
    rig.backend.register(responder.clone()).await?;
    let mut new = call(None)?;
    new.record
        .policy
        .as_mut()
        .ok_or("a sample call has a policy")?
        .result_retention_ms = retention_ms;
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
    Ok((new.call_id, attempt))
}

async fn complete_ok(rig: &Rig, attempt: &AttemptRef) -> Result<(), BoxError> {
    rig.backend
        .complete(
            attempt,
            AttemptResult::Ok {
                result: Bytes::from_static(b"done"),
            },
            Next::Final,
        )
        .await?;
    Ok(())
}

async fn expiry_of(rig: &Rig, call_id: &CallId) -> Result<Option<i64>, BoxError> {
    let record = rig.backend.call(call_id).await?.ok_or("the call is gone")?;
    Ok(record.expires_at.map(Ts::unix_micros))
}

async fn records_of(rig: &Rig, call_id: &CallId) -> Result<i64, BoxError> {
    rig.count(&format!(
        "SELECT count(*) FROM \"{}\".dedup_records WHERE call_id = '{call_id}'",
        rig.schema
    ))
    .await
}

#[tokio::test]
async fn a_call_whose_retention_is_longer_than_the_dedup_window_is_kept_for_its_retention()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let (call_id, attempt) = claimed_with_a_record(&rig, 86_400_000).await?;

    complete_ok(&rig, &attempt).await?;

    assert_eq!(
        expiry_of(&rig, &call_id).await?,
        Some(START + DAY_MICROS),
        "a record that expires after {WINDOW_MICROS} microseconds does not shorten the retention of a day"
    );
    Ok(())
}

// The three tests below pin what the Redis Backend does and the Postgres Backend follows: the call is kept as long as
// its Dedup Record only while the call still owns an `IN_FLIGHT` record that its end completes. The memory
// Backend floors the expiry by the record's window whether or not it found such a record.

#[tokio::test]
async fn a_call_that_ends_without_completing_its_record_is_kept_for_its_retention_alone()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let (call_id, attempt) = claimed_with_a_record(&rig, RETENTION_MS).await?;

    rig.backend
        .complete(
            &attempt,
            AttemptResult::Failed {
                detail: "the handler crashed".to_owned(),
                detail_code: String::new(),
            },
            Next::Final,
        )
        .await?;

    assert_eq!(
        records_of(&rig, &call_id).await?,
        0,
        "the end released the record"
    );
    assert_eq!(expiry_of(&rig, &call_id).await?, Some(START + 1_000_000));
    Ok(())
}

#[tokio::test]
async fn a_call_whose_record_another_call_owns_is_kept_for_its_retention_alone_and_leaves_the_record()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let (call_id, attempt) = claimed_with_a_record(&rig, RETENTION_MS).await?;
    rig.connection()
        .await?
        .client
        .batch_execute(&format!(
            "UPDATE \"{}\".dedup_records SET call_id = 'c_another' WHERE call_id = '{call_id}'",
            rig.schema
        ))
        .await?;

    complete_ok(&rig, &attempt).await?;

    assert_eq!(expiry_of(&rig, &call_id).await?, Some(START + 1_000_000));
    assert_eq!(
        rig.count(&format!(
            "SELECT count(*) FROM \"{}\".dedup_records WHERE call_id = 'c_another' AND state = 'IN_FLIGHT'",
            rig.schema
        ))
        .await?,
        1,
        "the record of the other call is as it was"
    );
    Ok(())
}

#[tokio::test]
async fn a_call_whose_record_is_gone_is_kept_for_its_retention_alone() -> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let (call_id, attempt) = claimed_with_a_record(&rig, RETENTION_MS).await?;
    rig.connection()
        .await?
        .client
        .batch_execute(&format!(
            "DELETE FROM \"{}\".dedup_records WHERE call_id = '{call_id}'",
            rig.schema
        ))
        .await?;

    complete_ok(&rig, &attempt).await?;

    assert_eq!(expiry_of(&rig, &call_id).await?, Some(START + 1_000_000));
    Ok(())
}
