//! The claim against a real server: what it refuses before it writes anything, and the points where claimers meet.

use std::time::Duration;

use crate::contention::{OP, Rig, registration, rig};
use crate::queues::claiming;
use ostrel_backend::types::ClaimContinuation;
use ostrel_backend::{Backend, BackendError, BoxError};
use ostrel_values::NodeId;

async fn claims_written(rig: &Rig) -> Result<i64, BoxError> {
    rig.count(&format!("SELECT count(*) FROM \"{}\".claims", rig.schema))
        .await
}

fn continuation(
    reg_id: impl std::fmt::Display,
    enqueued_at: &str,
    inv_id: &str,
) -> Result<ClaimContinuation, BoxError> {
    Ok(ClaimContinuation::try_from(format!(
        r#"{{"r":"{reg_id}","q":{{"{OP}":{{"default":["{enqueued_at}","{inv_id}"]}}}}}}"#
    ))?)
}

#[tokio::test]
async fn a_continuation_with_a_position_beyond_what_a_bigint_holds_is_invalid_and_writes_nothing()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let registered = registration(NodeId::generate())?;
    rig.backend.register(registered.clone()).await?;

    let mut refused = Vec::new();
    for (enqueued_at, inv_id) in [
        ("9999999999999999999", "1"),
        ("1234567890123456789012345", "1"),
        ("1", "9999999999999999999"),
        ("1", "1234567890123456789012345"),
    ] {
        let mut request = claiming(&registered, "claim-1", 1)?;
        request.continuation = Some(continuation(registered.reg_id, enqueued_at, inv_id)?);
        refused.push(rig.backend.claim_invocations(request).await);
    }

    for answer in &refused {
        assert!(
            matches!(answer, Err(BackendError::Invalid { .. })),
            "{answer:?}"
        );
    }
    assert_eq!(claims_written(&rig).await?, 0, "nothing was written");
    let mut request = claiming(&registered, "claim-1", 1)?;
    request.continuation = Some(continuation(registered.reg_id, "1700000000000000", "1")?);
    let accepted = rig.backend.claim_invocations(request).await?;
    assert_eq!(
        (accepted.invocations.len(), accepted.continuation),
        (0, None),
        "a position a bigint holds is read, and the claim id the refusals left free is used"
    );
    assert_eq!(claims_written(&rig).await?, 1);
    Ok(())
}
