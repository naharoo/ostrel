//! The queues against a real server, each contested point held open on a second connection: a claim never waits
//! for a call another transaction holds, a dispatch that waits for its call is not seen by a claim before it
//! lands, a serialization failure and a deadlock each roll back and leave nothing, and the counts of the cluster
//! read what the queues hold.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use crate::admission::{START, at, call};
use crate::claim_paths::{queued_unassigned, to_unassigned};
use crate::contention::{CONDITION_WITHIN, OP, Rig, done, op, package, registration, rig, write};
use crate::support;
use ostrel_backend::types::{
    ClaimId, ClaimRequest, Claimed, DispatchSpec, QueueGroup, Registration, Seq, SpanId, Target,
    Transition,
};
use ostrel_backend::{Backend, BackendError, BoxError};
use ostrel_gateway_proto::identifiers::{AttemptNumber, Branch, CallId, GroupName};
use ostrel_values::NodeId;
use tokio::task::JoinHandle;

pub(crate) fn to_group(group: &str, span: u8) -> Result<DispatchSpec, BoxError> {
    Ok(DispatchSpec {
        target: Target::Group {
            branch: Branch::Unicast,
            group: group.parse::<GroupName>()?,
            span_id: SpanId::try_from([span; 8])?,
        },
        attempt: AttemptNumber::try_from(1)?,
        queue_expires_at: at(START + 30_000_000)?,
        avoid_session: None,
        collect: None,
        prefer: None,
    })
}

pub(crate) fn claiming(
    registration: &Registration,
    claim_id: &str,
    max: u32,
) -> Result<ClaimRequest, BoxError> {
    Ok(ClaimRequest {
        claim_id: ClaimId::try_from(claim_id)?,
        reg_id: registration.reg_id,
        session_id: registration.session_id.clone(),
        node_id: registration.node_id,
        max,
        lease_ttl: Duration::from_secs(30),
        continuation: None,
    })
}

pub(crate) fn calls_of(claimed: &Claimed) -> Vec<CallId> {
    claimed
        .invocations
        .iter()
        .map(|invocation| invocation.attempt_ref.call_id)
        .collect()
}

pub(crate) async fn admitted(rig: &Rig) -> Result<CallId, BoxError> {
    let new = call(None)?;
    rig.backend.admit(new.clone()).await?;
    Ok(new.call_id)
}

pub(crate) async fn queued(rig: &Rig, span: u8) -> Result<CallId, BoxError> {
    let call_id = admitted(rig).await?;
    let dispatched = rig
        .backend
        .dispatch(&call_id, to_group("default", span)?)
        .await?;
    assert!(
        matches!(dispatched, Transition::Applied(_)),
        "{dispatched:?}"
    );
    Ok(call_id)
}

pub(crate) async fn lock_call(
    gate: &crate::contention::Gate,
    rig: &Rig,
    call_id: &CallId,
) -> Result<(), BoxError> {
    gate.client
        .batch_execute(&format!(
            "SELECT 1 FROM \"{}\".calls WHERE call_id = '{call_id}' FOR UPDATE",
            rig.schema
        ))
        .await?;
    Ok(())
}

#[tokio::test]
async fn a_claim_passes_over_an_invocation_whose_call_another_transaction_holds_and_takes_it_once_released()
 {
    let rig = rig(Duration::from_secs(5)).await.unwrap();
    let registered = registration(NodeId::generate()).unwrap();
    rig.backend.register(registered.clone()).await.unwrap();
    let held = queued(&rig, 1).await.unwrap();
    let free = queued(&rig, 2).await.unwrap();
    let gate = rig.gate().await.unwrap();
    lock_call(&gate, &rig, &held).await.unwrap();

    let while_held = rig
        .backend
        .claim_invocations(claiming(&registered, "claim-1", 2).unwrap())
        .await
        .unwrap();
    gate.client.batch_execute("ROLLBACK").await.unwrap();
    let once_released = rig
        .backend
        .claim_invocations(claiming(&registered, "claim-2", 2).unwrap())
        .await
        .unwrap();

    assert_eq!(calls_of(&while_held), vec![free]);
    assert_eq!(calls_of(&once_released), vec![held]);
}

#[tokio::test]
async fn a_claim_is_not_held_up_by_a_dispatch_that_waits_for_its_call_and_takes_the_call_once_the_dispatch_has_landed()
 {
    let rig = rig(Duration::from_secs(30)).await.unwrap();
    let registered = registration(NodeId::generate()).unwrap();
    rig.backend.register(registered.clone()).await.unwrap();
    let call_id = admitted(&rig).await.unwrap();
    let gate = rig.gate().await.unwrap();
    let watcher = rig.watcher().await.unwrap();
    lock_call(&gate, &rig, &call_id).await.unwrap();
    let mut dispatching: JoinHandle<Result<Transition, BackendError>> = {
        let backend = Arc::clone(&rig.backend);
        let spec = to_group("default", 1).unwrap();
        tokio::spawn(async move { backend.dispatch(&call_id, spec).await })
    };
    rig.until_waiting_in(&watcher, "dispatch_call", &mut dispatching)
        .await
        .unwrap();

    rig.backend
        .claim_invocations(claiming(&registered, "claim-1", 1).unwrap())
        .await
        .unwrap();
    let still_waiting = !dispatching.is_finished();
    gate.client.batch_execute("ROLLBACK").await.unwrap();
    let transition = done(dispatching).await.unwrap().unwrap();
    let after = rig
        .backend
        .claim_invocations(claiming(&registered, "claim-2", 1).unwrap())
        .await
        .unwrap();

    assert!(
        still_waiting,
        "the claim returned while the dispatch still waited for its call"
    );
    assert!(
        matches!(transition, Transition::Applied(_)),
        "{transition:?}"
    );
    assert_eq!(calls_of(&after), vec![call_id]);
}

#[tokio::test]
async fn a_dispatch_that_waited_for_a_call_another_transaction_ended_decides_on_the_state_it_found_after_the_wait()
 {
    let rig = rig(Duration::from_secs(30)).await.unwrap();
    let call_id = admitted(&rig).await.unwrap();
    let gate = rig.gate().await.unwrap();
    let watcher = rig.watcher().await.unwrap();
    gate.client
        .batch_execute(&format!(
            "UPDATE \"{}\".calls SET state = 'COMPLETED' WHERE call_id = '{call_id}'",
            rig.schema
        ))
        .await
        .unwrap();
    let mut dispatching: JoinHandle<Result<Transition, BackendError>> = {
        let backend = Arc::clone(&rig.backend);
        let spec = to_group("default", 1).unwrap();
        tokio::spawn(async move { backend.dispatch(&call_id, spec).await })
    };
    rig.until_waiting_in(&watcher, "dispatch_call", &mut dispatching)
        .await
        .unwrap();

    gate.client.batch_execute("COMMIT").await.unwrap();
    let transition = done(dispatching).await.unwrap().unwrap();

    assert_eq!(transition, Transition::Stale);
    assert_eq!(
        rig.count(&format!(
            "SELECT count(*) FROM \"{}\".invocations",
            rig.schema
        ))
        .await
        .unwrap(),
        0,
        "nothing was queued"
    );
}

#[tokio::test]
async fn a_serialization_failure_in_a_dispatch_rolled_it_back_and_leaves_it_not_executed() {
    let rig = rig(Duration::from_secs(30)).await.unwrap();
    let call_id = admitted(&rig).await.unwrap();
    support::administer(
        rig.running.admin_url(),
        &format!(
            "CREATE FUNCTION \"{schema}\".refuse_to_serialize() RETURNS trigger LANGUAGE plpgsql AS $$ \
             BEGIN RAISE EXCEPTION 'could not serialize access' USING ERRCODE = '40001'; END $$; \
             CREATE TRIGGER refuse_to_serialize BEFORE INSERT ON \"{schema}\".invocations \
             FOR EACH ROW EXECUTE FUNCTION \"{schema}\".refuse_to_serialize()",
            schema = rig.schema
        ),
    )
    .await
    .unwrap();

    let error = rig
        .backend
        .dispatch(&call_id, to_group("default", 1).unwrap())
        .await
        .unwrap_err();

    let BackendError::NotExecuted { source } = error else {
        panic!("{error:?}");
    };
    assert_eq!(
        source
            .downcast_ref::<tokio_postgres::Error>()
            .and_then(tokio_postgres::Error::code),
        Some(&tokio_postgres::error::SqlState::T_R_SERIALIZATION_FAILURE)
    );
    for (what, sql) in [
        (
            "dispatched attempts",
            "SELECT count(*) FROM {s}.dispatched_attempts",
        ),
        ("invocations", "SELECT count(*) FROM {s}.invocations"),
        (
            "queue expiry entries",
            "SELECT count(*) FROM {s}.expiry WHERE kind = 'Queue'",
        ),
    ] {
        let sql = sql.replace("{s}", &format!("\"{}\"", rig.schema));
        assert_eq!(rig.count(&sql).await.unwrap(), 0, "no {what}");
    }
    assert_eq!(
        rig.count(&format!(
            "SELECT count(*) FROM \"{}\".calls WHERE state = 'ADMITTED'",
            rig.schema
        ))
        .await
        .unwrap(),
        1,
        "the call is still admitted"
    );
    assert_eq!(
        rig.count(&format!(
            "SELECT count(*) FROM \"{}\".expiry WHERE kind = 'Dispatch'",
            rig.schema
        ))
        .await
        .unwrap(),
        1,
        "its dispatch watchdog is still in place"
    );
}

/// Waits until the session `pid` waits for a lock.
async fn until_session_waits(watcher: &crate::contention::Gate, pid: i32) -> Result<(), BoxError> {
    tokio::time::timeout(CONDITION_WITHIN, async {
        loop {
            let waiting = watcher
                .client
                .query_typed(
                    &format!(
                        "SELECT count(*) FROM pg_stat_activity WHERE pid = {pid} AND wait_event_type = 'Lock'"
                    ),
                    &[],
                )
                .await?;
            if waiting.first().ok_or("no row")?.get::<_, i64>(0) == 1 {
                return Ok::<(), BoxError>(());
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await?
}

#[tokio::test]
async fn a_deadlock_the_server_broke_in_a_victim_that_closed_the_cycle_rolled_it_back_and_leaves_it_not_executed()
 {
    let rig = rig(Duration::from_secs(30)).await.unwrap();
    rig.backend
        .put_revision(write(1).unwrap(), Seq::from(0))
        .await
        .unwrap();
    let other_op = "acme.orders.v1.Orders/Cancel";
    let key = |name: &str| format!("hashtextextended('\"{}\".op:{name}', 0)", rig.schema);
    let first_is_create = support::ask(
        rig.running.admin_url(),
        &format!("SELECT ({} < {})::text", key(OP), key(other_op)),
    )
    .await
    .unwrap()
        == "true";
    let (earlier, later) = if first_is_create {
        (OP, other_op)
    } else {
        (other_op, OP)
    };
    let holds_later = rig.gate().await.unwrap();
    let holds_earlier = rig.gate().await.unwrap();
    let watcher = rig.watcher().await.unwrap();
    holds_later
        .client
        .batch_execute(&format!(
            "SET LOCAL deadlock_timeout = '1h'; SELECT pg_advisory_xact_lock({})",
            key(later)
        ))
        .await
        .unwrap();
    holds_earlier
        .client
        .batch_execute(&format!("SELECT pg_advisory_xact_lock({})", key(earlier)))
        .await
        .unwrap();
    let mut deletion = {
        let backend = Arc::clone(&rig.backend);
        let ops = BTreeSet::from([op().unwrap(), other_op.parse().unwrap()]);
        tokio::spawn(async move {
            backend
                .delete_contract(&package().unwrap(), Seq::from(1), &ops)
                .await
        })
    };
    rig.until_waiting_in(&watcher, "delete_contract", &mut deletion)
        .await
        .unwrap();
    let sequence = format!("SELECT seq FROM \"{}\".contract_seq FOR UPDATE", rig.schema);
    let gate_pid = holds_later.pid;
    let waiting_for_the_sequence: JoinHandle<_> = tokio::spawn(async move {
        let locked = holds_later.client.batch_execute(&sequence).await;
        (holds_later, locked)
    });
    until_session_waits(&watcher, gate_pid).await.unwrap();

    holds_earlier.client.batch_execute("COMMIT").await.unwrap();
    let error = done(deletion).await.unwrap().unwrap_err();

    let BackendError::NotExecuted { source } = error else {
        panic!("{error:?}");
    };
    assert_eq!(
        source
            .downcast_ref::<tokio_postgres::Error>()
            .and_then(tokio_postgres::Error::code),
        Some(&tokio_postgres::error::SqlState::T_R_DEADLOCK_DETECTED)
    );
    let (holds_later, locked) = done(waiting_for_the_sequence).await.unwrap();
    locked.unwrap();
    holds_later.client.batch_execute("ROLLBACK").await.unwrap();
    assert_eq!(
        rig.backend.contracts(Seq::from(0)).await.unwrap().seq,
        Seq::from(1),
        "the deletion that was rolled back left the sequence where it was"
    );
}

#[tokio::test]
async fn the_counts_of_the_cluster_read_the_calls_in_flight_and_the_invocations_each_queue_holds() {
    let rig = rig(Duration::from_secs(30)).await.unwrap();
    let registered = registration(NodeId::generate()).unwrap();
    rig.backend.register(registered.clone()).await.unwrap();
    queued(&rig, 1).await.unwrap();
    queued(&rig, 2).await.unwrap();
    admitted(&rig).await.unwrap();

    let before = rig.backend.cluster_counts().await.unwrap();
    rig.backend
        .claim_invocations(claiming(&registered, "claim-1", 1).unwrap())
        .await
        .unwrap();
    let after = rig.backend.cluster_counts().await.unwrap();

    let queue = (op().unwrap(), QueueGroup::Group("default".parse().unwrap()));
    assert_eq!(before.calls_in_flight.get(&op().unwrap()), Some(&3));
    assert_eq!(before.queue_depth.get(&queue), Some(&2));
    assert_eq!(after.calls_in_flight.get(&op().unwrap()), Some(&3));
    assert_eq!(after.queue_depth.get(&queue), Some(&1));
}

#[tokio::test]
async fn the_counts_of_the_cluster_name_the_unassigned_queue_apart_from_the_queues_of_groups() {
    let rig = rig(Duration::from_secs(30)).await.unwrap();
    queued(&rig, 1).await.unwrap();
    queued_unassigned(&rig, to_unassigned(None, None).unwrap())
        .await
        .unwrap();
    queued_unassigned(&rig, to_unassigned(None, None).unwrap())
        .await
        .unwrap();

    let counts = rig.backend.cluster_counts().await.unwrap();

    assert_eq!(
        counts.queue_depth,
        std::collections::BTreeMap::from([
            (
                (op().unwrap(), QueueGroup::Group("default".parse().unwrap())),
                1
            ),
            ((op().unwrap(), QueueGroup::Unassigned), 2),
        ])
    );
}
