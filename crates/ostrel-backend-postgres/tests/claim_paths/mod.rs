//! The claim against a real server: what it refuses before it writes anything, and the points where claimers meet.

use std::time::Duration;

use crate::admission::{START, at, call};
use crate::contention::{OP, Rig, registration, rig};
use crate::queues::{admitted, calls_of, claiming, lock_call, queued, to_group};
use std::sync::Arc;

use ostrel_backend::types::{
    ClaimContinuation, ClaimId, DispatchSpec, DispatchedClaim, LocalClaim, Registration, SessionId,
    SpanId, Target,
};
use ostrel_backend::{Backend, BackendError, BoxError};
use ostrel_gateway_proto::identifiers::{AttemptNumber, CallId, GroupName, RegId};
use ostrel_proto::ostrel::internal::v1::policy_snapshot::GroupLimits;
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

#[tokio::test]
async fn a_continuation_position_of_eighteen_digits_is_read_and_one_of_nineteen_is_refused_though_a_bigint_holds_it()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let registered = registration(NodeId::generate())?;
    rig.backend.register(registered.clone()).await?;

    let mut refused = Vec::new();
    for (enqueued_at, inv_id) in [("1000000000000000000", "1"), ("1", "1000000000000000000")] {
        let mut too_long = claiming(&registered, "claim-1", 1)?;
        too_long.continuation = Some(continuation(registered.reg_id, enqueued_at, inv_id)?);
        refused.push(rig.backend.claim_invocations(too_long).await);
    }
    let mut longest = claiming(&registered, "claim-1", 1)?;
    longest.continuation = Some(continuation(
        registered.reg_id,
        "999999999999999999",
        "999999999999999999",
    )?);
    let accepted = rig.backend.claim_invocations(longest).await?;

    for answer in &refused {
        assert!(
            matches!(answer, Err(BackendError::Invalid { .. })),
            "{answer:?}"
        );
    }
    assert_eq!(
        (accepted.invocations.len(), accepted.continuation),
        (0, None)
    );
    assert_eq!(
        claims_written(&rig).await?,
        1,
        "only the accepted claim wrote"
    );
    Ok(())
}

pub(crate) fn to_unassigned(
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

pub(crate) async fn queued_unassigned(rig: &Rig, spec: DispatchSpec) -> Result<CallId, BoxError> {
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

#[tokio::test]
async fn a_claim_of_a_group_does_not_wait_behind_a_step_that_waits_for_its_call()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(60)).await?;
    let stepping = registered_in("default", "session-a")?;
    let claimer = registered_in("default", "session-b")?;
    rig.backend.register(stepping.clone()).await?;
    rig.backend.register(claimer.clone()).await?;
    let waiting = admitted(&rig).await?;
    let queued_call = queued(&rig, 1).await?;
    let gate = rig.gate().await?;
    let watcher = rig.watcher().await?;
    lock_call(&gate, &rig, &waiting).await?;
    let mut step = {
        let backend = Arc::clone(&rig.backend);
        let spec = to_group("default", 2)?;
        let local = LocalClaim {
            claim_id: ClaimId::try_from("step-1")?,
            reg_id: stepping.reg_id,
            session_id: stepping.session_id.clone(),
            node_id: stepping.node_id,
            lease_ttl: Duration::from_secs(30),
        };
        tokio::spawn(async move { backend.dispatch_and_claim(&waiting, spec, local).await })
    };
    rig.until_waiting_in(&watcher, "dispatch_and_claim", &mut step)
        .await?;
    let claim = {
        let backend = Arc::clone(&rig.backend);
        let request = claiming(&claimer, "claim-1", 1)?;
        tokio::spawn(async move { backend.claim_invocations(request).await })
    };

    rig.until_waiting_or_ended(&watcher, "claim_invocations", &claim)
        .await?;
    let ended_without_waiting = claim.is_finished();
    gate.client.batch_execute("ROLLBACK").await?;

    assert!(
        ended_without_waiting,
        "the claim waited for a lock while the step waited for its call"
    );
    let taken = crate::contention::done(claim).await??;
    assert_eq!(calls_of(&taken), vec![queued_call]);
    let stepped = crate::contention::done(step).await??;
    assert!(
        matches!(stepped, DispatchedClaim::Claimed { .. }),
        "{stepped:?}"
    );
    Ok(())
}

pub(crate) fn limited_to_one() -> Result<ostrel_backend::types::NewCall, BoxError> {
    let mut limited = call(None)?;
    if let Some(policy) = limited.record.policy.as_mut() {
        policy.group_max_in_flight = Some(GroupLimits {
            default_limit: Some(1),
            per_group: std::collections::HashMap::new(),
        });
    }
    Ok(limited)
}

#[tokio::test]
async fn a_claim_that_finds_a_head_in_each_queue_of_an_op_takes_only_as_many_as_the_group_limit_leaves_room_for()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let claimer = registered_in("default", "session-a")?;
    rig.backend.register(claimer.clone()).await?;
    let in_the_group = limited_to_one()?;
    let in_the_unassigned = limited_to_one()?;
    for (new, spec) in [
        (&in_the_group, to_group("default", 1)?),
        (&in_the_unassigned, to_unassigned(None, None)?),
    ] {
        rig.backend.admit(new.clone()).await?;
        rig.backend.dispatch(&new.call_id, spec).await?;
    }

    let taken = rig
        .backend
        .claim_invocations(claiming(&claimer, "claim-1", 2)?)
        .await?;

    assert_eq!(
        calls_of(&taken),
        vec![in_the_group.call_id],
        "the second head had room when the claim read it and none once the first was taken"
    );
    assert_eq!(
        rig.count(&format!(
            "SELECT count(*) FROM \"{}\".invocations WHERE call_id = '{}'",
            rig.schema, in_the_unassigned.call_id
        ))
        .await?,
        1,
        "and it stays queued for a claim that has room"
    );
    Ok(())
}

#[tokio::test]
async fn an_invocation_whose_call_is_gone_is_dropped_with_its_timer_by_the_claim_that_finds_it()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let claimer = registered_in("default", "session-a")?;
    rig.backend.register(claimer.clone()).await?;
    let lost = queued(&rig, 1).await?;
    let kept = queued(&rig, 2).await?;
    let admin = rig.connection().await?;
    admin
        .client
        .batch_execute(&format!(
            "DELETE FROM \"{}\".calls WHERE call_id = '{lost}'",
            rig.schema
        ))
        .await?;
    let timers = format!(
        "SELECT count(*) FROM \"{}\".expiry WHERE kind = 'Queue' AND starts_with(subject, '{lost}|')",
        rig.schema
    );
    assert_eq!(
        rig.count(&timers).await?,
        1,
        "the lost call's invocation has its queue timer"
    );

    let taken = rig
        .backend
        .claim_invocations(claiming(&claimer, "claim-1", 2)?)
        .await?;

    assert_eq!(calls_of(&taken), vec![kept]);
    assert_eq!(rows_of(&rig, "invocations", &lost).await?, 0);
    assert_eq!(rig.count(&timers).await?, 0);
    Ok(())
}

async fn rows_of(rig: &Rig, table: &str, call_id: &CallId) -> Result<i64, BoxError> {
    rig.count(&format!(
        "SELECT count(*) FROM \"{}\".{table} WHERE call_id = '{call_id}'",
        rig.schema
    ))
    .await
}

fn group_lock_text(rig: &Rig) -> String {
    format!("\"{}\".group:{OP}:default", rig.schema)
}

async fn hold_group_lock(gate: &crate::contention::Gate, rig: &Rig) -> Result<(), BoxError> {
    gate.client
        .batch_execute(&format!(
            "SELECT pg_advisory_xact_lock(hashtextextended('{}', 0))",
            group_lock_text(rig)
        ))
        .await?;
    Ok(())
}

pub(crate) async fn queued_with_limit(
    rig: &Rig,
    span: u8,
) -> Result<ostrel_gateway_proto::identifiers::CallId, BoxError> {
    let limited = limited_to_one()?;
    rig.backend.admit(limited.clone()).await?;
    rig.backend
        .dispatch(&limited.call_id, to_group("default", span)?)
        .await?;
    Ok(limited.call_id)
}

fn stepping_claim(registration: &Registration, claim_id: &str) -> Result<LocalClaim, BoxError> {
    Ok(LocalClaim {
        claim_id: ClaimId::try_from(claim_id)?,
        reg_id: registration.reg_id,
        session_id: registration.session_id.clone(),
        node_id: registration.node_id,
        lease_ttl: Duration::from_secs(30),
    })
}

#[tokio::test]
async fn a_claim_of_an_op_none_of_whose_calls_carries_a_limit_takes_no_group_lock()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(60)).await?;
    let claimer = registered_in("default", "session-a")?;
    rig.backend.register(claimer.clone()).await?;
    let unlimited = queued(&rig, 1).await?;
    let gate = rig.gate().await?;
    let watcher = rig.watcher().await?;
    hold_group_lock(&gate, &rig).await?;
    let claim = {
        let backend = Arc::clone(&rig.backend);
        let request = claiming(&claimer, "claim-1", 1)?;
        tokio::spawn(async move { backend.claim_invocations(request).await })
    };

    rig.until_waiting_or_ended(&watcher, "claim_invocations", &claim)
        .await?;
    let ended_without_waiting = claim.is_finished();
    gate.client.batch_execute("ROLLBACK").await?;

    assert!(
        ended_without_waiting,
        "the claim waited for the group lock though no call of the op carries a limit"
    );
    assert_eq!(
        calls_of(&crate::contention::done(claim).await??),
        vec![unlimited]
    );
    Ok(())
}

#[tokio::test]
async fn a_claim_of_an_op_with_a_limited_call_in_flight_waits_for_the_group_lock_though_it_takes_an_unlimited_one()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(60)).await?;
    let claimer = registered_in("default", "session-a")?;
    rig.backend.register(claimer.clone()).await?;
    let limited = queued_with_limit(&rig, 1).await?;
    let gate = rig.gate().await?;
    let watcher = rig.watcher().await?;
    hold_group_lock(&gate, &rig).await?;
    let mut claim = {
        let backend = Arc::clone(&rig.backend);
        let request = claiming(&claimer, "claim-1", 1)?;
        tokio::spawn(async move { backend.claim_invocations(request).await })
    };

    let waiting = rig
        .until_waiting_in(&watcher, "claim_invocations", &mut claim)
        .await;
    gate.client.batch_execute("ROLLBACK").await?;
    waiting?;

    assert_eq!(
        calls_of(&crate::contention::done(claim).await??),
        vec![limited]
    );
    Ok(())
}

#[tokio::test]
async fn a_claim_that_read_no_limited_call_leaves_one_that_arrived_before_it_read_its_queue_for_the_next_claim()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(60)).await?;
    let claimer = registered_in("default", "session-a")?;
    rig.backend.register(claimer.clone()).await?;
    let gate = rig.gate().await?;
    let watcher = rig.watcher().await?;
    gate.client
        .batch_execute(&format!(
            "SELECT 1 FROM \"{}\".registrations WHERE reg_id = '{}' FOR UPDATE",
            rig.schema, claimer.reg_id
        ))
        .await?;
    let mut first = {
        let backend = Arc::clone(&rig.backend);
        let request = claiming(&claimer, "claim-1", 1)?;
        tokio::spawn(async move { backend.claim_invocations(request).await })
    };
    rig.until_waiting_in(&watcher, "claim_invocations", &mut first)
        .await?;
    let limited = queued_with_limit(&rig, 1).await?;
    gate.client.batch_execute("ROLLBACK").await?;

    let passed = crate::contention::done(first).await??;

    assert_eq!(
        calls_of(&passed),
        Vec::<ostrel_gateway_proto::identifiers::CallId>::new(),
        "a limit is counted by claims that hold the group lock, and this one took none"
    );
    assert_eq!(rows_of(&rig, "invocations", &limited).await?, 1);
    let next = rig
        .backend
        .claim_invocations(claiming(&claimer, "claim-2", 1)?)
        .await?;
    assert_eq!(calls_of(&next), vec![limited]);
    Ok(())
}

#[tokio::test]
async fn a_step_of_a_call_without_a_limit_takes_no_group_lock() -> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(60)).await?;
    let stepping = registered_in("default", "session-a")?;
    rig.backend.register(stepping.clone()).await?;
    let unlimited = admitted(&rig).await?;
    let gate = rig.gate().await?;
    let watcher = rig.watcher().await?;
    hold_group_lock(&gate, &rig).await?;
    let step = {
        let backend = Arc::clone(&rig.backend);
        let spec = to_group("default", 2)?;
        let local = stepping_claim(&stepping, "step-1")?;
        tokio::spawn(async move { backend.dispatch_and_claim(&unlimited, spec, local).await })
    };

    rig.until_waiting_or_ended(&watcher, "dispatch_and_claim", &step)
        .await?;
    let ended_without_waiting = step.is_finished();
    gate.client.batch_execute("ROLLBACK").await?;

    assert!(
        ended_without_waiting,
        "the step waited for the group lock though its call carries no limit"
    );
    let stepped = crate::contention::done(step).await??;
    assert!(
        matches!(stepped, DispatchedClaim::Claimed { .. }),
        "{stepped:?}"
    );
    Ok(())
}

#[tokio::test]
async fn a_step_of_a_limited_call_waits_for_the_group_lock() -> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(60)).await?;
    let stepping = registered_in("default", "session-a")?;
    rig.backend.register(stepping.clone()).await?;
    let limited = limited_to_one()?;
    rig.backend.admit(limited.clone()).await?;
    let gate = rig.gate().await?;
    let watcher = rig.watcher().await?;
    hold_group_lock(&gate, &rig).await?;
    let mut step = {
        let backend = Arc::clone(&rig.backend);
        let spec = to_group("default", 2)?;
        let local = stepping_claim(&stepping, "step-1")?;
        let call_id = limited.call_id;
        tokio::spawn(async move { backend.dispatch_and_claim(&call_id, spec, local).await })
    };

    let waiting = rig
        .until_waiting_in(&watcher, "dispatch_and_claim", &mut step)
        .await;
    gate.client.batch_execute("ROLLBACK").await?;
    waiting?;

    let stepped = crate::contention::done(step).await??;
    assert!(
        matches!(stepped, DispatchedClaim::Claimed { .. }),
        "{stepped:?}"
    );
    Ok(())
}
