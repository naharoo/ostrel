//! The claim against a real server: what it refuses before it writes anything, and the points where claimers meet.

use std::time::Duration;

use crate::admission::{START, at, call};
use crate::contention::{OP, Rig, registration, rig};
use crate::queues::{calls_of, claiming};
use ostrel_backend::types::{ClaimContinuation, DispatchSpec, Registration, SessionId, SpanId, Target};
use ostrel_backend::{Backend, BackendError, BoxError};
use ostrel_gateway_proto::identifiers::{AttemptNumber, CallId, GroupName, RegId};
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

fn to_unassigned(
    allowed_groups: Option<Vec<GroupName>>,
    avoid_session: Option<SessionId>,
) -> Result<DispatchSpec, BoxError> {
    Ok(DispatchSpec {
        target: Target::Unassigned {
            allowed_groups,
            span_id: SpanId::try_from([1; 8])?,
        },
        attempt: AttemptNumber::try_from(1)?,
        queue_expires_at: at(START + 30_000_000)?,
        avoid_session,
        collect: None,
        prefer: None,
    })
}

async fn queued_unassigned(rig: &Rig, spec: DispatchSpec) -> Result<CallId, BoxError> {
    let new = call(None)?;
    rig.backend.admit(new.clone()).await?;
    rig.backend.dispatch(&new.call_id, spec).await?;
    Ok(new.call_id)
}

fn registered_in(group: &str, session: &str) -> Result<Registration, BoxError> {
    Ok(Registration {
        reg_id: RegId::generate(),
        group: group.parse::<GroupName>()?,
        session_id: SessionId::try_from(session)?,
        ..registration(NodeId::generate())?
    })
}

/// A claim of `claimer` that has run to its end and is held open, so that it still holds every lock it took.
async fn claim_held_open(
    rig: &Rig,
    gate: &crate::contention::Gate,
    claimer: &Registration,
) -> Result<(), BoxError> {
    let rows = gate
        .client
        .query_typed(
            &format!(
                "SELECT r_tag, r_call_id FROM \"{}\".claim_invocations('held', '{}', '{}', '{}', 1, 30000000, 60000000, 256, '')",
                rig.schema, claimer.reg_id, claimer.session_id, claimer.node_id
            ),
            &[],
        )
        .await?;
    let answered: Vec<(String, Option<String>)> =
        rows.iter().map(|row| (row.get(0), row.get(1))).collect();
    assert_eq!(
        answered,
        vec![("claimed".to_owned(), None)],
        "the held claim passed over what it found and took nothing"
    );
    Ok(())
}

#[tokio::test]
async fn a_claim_that_passed_an_invocation_over_does_not_keep_another_claimer_from_it_while_it_is_open()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let passing = registered_in("default", "session-a")?;
    let claimer = registered_in("other", "session-b")?;
    rig.backend.register(passing.clone()).await?;
    rig.backend.register(claimer.clone()).await?;
    let for_the_other_group =
        queued_unassigned(&rig, to_unassigned(Some(vec!["other".parse()?]), None)?).await?;
    let gate = rig.gate().await?;
    claim_held_open(&rig, &gate, &passing).await?;

    let taken = rig
        .backend
        .claim_invocations(claiming(&claimer, "claim-b", 1)?)
        .await?;
    gate.client.batch_execute("ROLLBACK").await?;

    assert_eq!(
        calls_of(&taken),
        vec![for_the_other_group],
        "the group the invocation names claims it although another claim passed it over and has not ended"
    );
    Ok(())
}

#[tokio::test]
async fn a_claim_that_was_kept_from_an_invocation_by_its_session_does_not_keep_another_claimer_from_it_while_it_is_open()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let avoided = registered_in("default", "session-a")?;
    let claimer = registered_in("other", "session-b")?;
    rig.backend.register(avoided.clone()).await?;
    rig.backend.register(claimer.clone()).await?;
    let avoiding = queued_unassigned(
        &rig,
        to_unassigned(None, Some(SessionId::try_from("session-a")?))?,
    )
    .await?;
    let gate = rig.gate().await?;
    claim_held_open(&rig, &gate, &avoided).await?;

    let taken = rig
        .backend
        .claim_invocations(claiming(&claimer, "claim-b", 1)?)
        .await?;
    gate.client.batch_execute("ROLLBACK").await?;

    assert_eq!(calls_of(&taken), vec![avoiding]);
    Ok(())
}
