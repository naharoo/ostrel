//! The rounds of a claim against a real server: which head of an op a round offers, where the claim leaves each
//! queue it read, what it does at the bound of its passes and at the edges of the window it reads a queue in.

use std::time::Duration;

use crate::admission::{START, call};
use crate::claim_paths::to_unassigned;
use crate::contention::{OP, Rig, registration, rig};
use crate::queues::{claiming, lock_call, to_group};
use crate::support;
use ostrel_backend::types::{DispatchSpec, NewCall, Registration, SessionId, Transition};
use ostrel_backend::{Backend, BoxError};
use ostrel_gateway_proto::identifiers::{CallId, OpId};
use ostrel_values::NodeId;

const CREATE: &str = OP;
const CANCEL: &str = "acme.orders.v1.Orders/Cancel";
const WINDOW: i64 = 64;

fn call_of(op: &str) -> Result<NewCall, BoxError> {
    let op: OpId = op.parse()?;
    let mut new = call(None)?;
    new.record.op_id = op.to_string();
    new.record.contract = op.package().to_string();
    new.op = op;
    Ok(new)
}

async fn registered_for(rig: &Rig, ops: &[&str]) -> Result<Registration, BoxError> {
    let mut registered = registration(NodeId::generate())?;
    registered.ops = ops
        .iter()
        .map(|op| op.parse::<OpId>())
        .collect::<Result<_, _>>()?;
    rig.backend.register(registered.clone()).await?;
    Ok(registered)
}

async fn queue_to(rig: &Rig, op: &str, spec: DispatchSpec) -> Result<CallId, BoxError> {
    let new = call_of(op)?;
    rig.backend.admit(new.clone()).await?;
    let dispatched = rig.backend.dispatch(&new.call_id, spec).await?;
    assert!(
        matches!(dispatched, Transition::Applied(_)),
        "{dispatched:?}"
    );
    Ok(new.call_id)
}

/// An invocation queued for a call that is gone.
async fn queue_gone(rig: &Rig, op: &str, spec: DispatchSpec) -> Result<CallId, BoxError> {
    let call_id = queue_to(rig, op, spec).await?;
    rig.connection()
        .await?
        .client
        .batch_execute(&format!(
            "DELETE FROM \"{}\".calls WHERE call_id = '{call_id}'",
            rig.schema
        ))
        .await?;
    Ok(call_id)
}

/// `count` invocations of the queue of `group` of the Create op, each for a call that does not exist.
async fn insert_gone(rig: &Rig, group: &str, count: i64) -> Result<(), BoxError> {
    rig.connection()
        .await?
        .client
        .batch_execute(&format!(
            "INSERT INTO \"{schema}\".invocations \
                 (op, grp, call_id, branch, attempt, enqueued_at, expires_at, avoid_session) \
             SELECT '{CREATE}', '{group}', 'gone-' || n, '', 1, {START}, {until}, '' \
             FROM generate_series(1, {count}) AS n",
            schema = rig.schema,
            until = START + 30_000_000
        ))
        .await?;
    Ok(())
}

async fn invocations_left(rig: &Rig) -> Result<i64, BoxError> {
    rig.count(&format!(
        "SELECT count(*) FROM \"{}\".invocations",
        rig.schema
    ))
    .await
}

struct Answered {
    calls: Vec<CallId>,
    continuation: String,
}

/// The claim function called with a bound of its own, in a transaction that commits.
async fn claim_bounded(
    rig: &Rig,
    claimer: &Registration,
    claim_id: &str,
    max: u32,
    bound: u32,
    continuation: &str,
) -> Result<Answered, BoxError> {
    let gate = rig.gate().await?;
    let rows = gate
        .client
        .query_typed(
            &format!(
                "SELECT r_tag, r_continuation, r_call_id FROM \"{}\".claim_invocations(\
                 '{claim_id}', '{}', '{}', '{}', {max}, 30000000, 60000000, {bound}, '{continuation}')",
                rig.schema, claimer.reg_id, claimer.session_id, claimer.node_id
            ),
            &[],
        )
        .await?;
    gate.client.batch_execute("COMMIT").await?;
    let mut calls = Vec::new();
    let mut continuation = String::new();
    for row in &rows {
        assert_eq!(row.get::<_, String>(0), "claimed");
        continuation = row.get(1);
        if let Some(call_id) = row.get::<_, Option<String>>(2) {
            calls.push(call_id.parse()?);
        }
    }
    Ok(Answered {
        calls,
        continuation,
    })
}

/// `["enqueued_at", "inv_id"]` of the invocation of a call, as a continuation writes a position.
async fn position_of(rig: &Rig, call_id: &CallId) -> Result<String, BoxError> {
    support::ask(
        rig.running.admin_url(),
        &format!(
            "SELECT json_build_array(enqueued_at::text, inv_id::text)::text FROM \"{}\".invocations \
             WHERE call_id = '{call_id}'",
            rig.schema
        ),
    )
    .await
}

async fn is_json(rig: &Rig, got: &str, expected: &str) -> Result<bool, BoxError> {
    Ok(support::ask(
        rig.running.admin_url(),
        &format!("SELECT ('{got}'::jsonb = '{expected}'::jsonb)::text"),
    )
    .await?
        == "true")
}

#[tokio::test]
async fn a_round_offers_one_head_of_an_op_the_older_of_its_two_queues_so_that_another_op_is_not_starved()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let claimer = registered_for(&rig, &[CREATE, CANCEL]).await?;
    let of_group = queue_to(&rig, CREATE, to_group("default", 1)?).await?;
    let unassigned = queue_to(&rig, CREATE, to_unassigned(None, None)?).await?;
    let other_op = queue_to(&rig, CANCEL, to_group("default", 2)?).await?;

    let taken = rig
        .backend
        .claim_invocations(claiming(&claimer, "claim-1", 2)?)
        .await?;

    assert_eq!(
        crate::queues::calls_of(&taken),
        vec![of_group, other_op],
        "the second invocation of the first op waits for the next round"
    );
    assert_eq!(
        rig.count(&format!(
            "SELECT count(*) FROM \"{}\".invocations WHERE call_id = '{unassigned}'",
            rig.schema
        ))
        .await?,
        1
    );
    Ok(())
}

#[tokio::test]
async fn a_claim_that_found_a_head_and_had_no_room_for_it_leaves_the_queue_before_it_so_that_the_next_claim_takes_it()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let claimer = registered_for(&rig, &[CREATE, CANCEL]).await?;
    let in_group = queue_to(&rig, CREATE, to_group("default", 1)?).await?;
    let gone_ahead = queue_gone(&rig, CREATE, to_unassigned(None, None)?).await?;
    let found = queue_to(&rig, CREATE, to_unassigned(None, None)?).await?;
    let first_stale = queue_gone(&rig, CANCEL, to_group("default", 2)?).await?;
    queue_gone(&rig, CANCEL, to_group("default", 3)?).await?;
    let in_group_at = position_of(&rig, &in_group).await?;
    let gone_ahead_at = position_of(&rig, &gone_ahead).await?;
    let first_stale_at = position_of(&rig, &first_stale).await?;

    let first = claim_bounded(&rig, &claimer, "claim-1", 1, 1, "").await?;
    let second = claim_bounded(&rig, &claimer, "claim-2", 1, 1, &first.continuation).await?;

    assert_eq!(first.calls, vec![in_group]);
    let expected = format!(
        r#"{{"r":"{}","q":{{"{CREATE}":{{"default":{in_group_at},"*":{gone_ahead_at}}},"{CANCEL}":{{"default":{first_stale_at},"*":"e"}}}}}}"#,
        claimer.reg_id
    );
    assert!(
        is_json(&rig, &first.continuation, &expected).await?,
        "{} is not {expected}",
        first.continuation
    );
    assert_eq!(
        second.calls,
        vec![found],
        "the head the first claim found and had no room for"
    );
    assert_eq!(second.continuation, "");
    Ok(())
}

#[tokio::test]
async fn a_head_that_cannot_be_taken_is_a_pass_that_the_bound_counts_and_the_claim_stops_at_it_leaving_it()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let claimer = registered_for(&rig, &[CREATE]).await?;
    let stale = queue_gone(&rig, CREATE, to_group("default", 1)?).await?;
    let held = queue_to(&rig, CREATE, to_group("default", 2)?).await?;
    let behind = queue_to(&rig, CREATE, to_group("default", 3)?).await?;
    let stale_at = position_of(&rig, &stale).await?;
    let gate = rig.gate().await?;
    lock_call(&gate, &rig, &held).await?;

    let while_held = claim_bounded(&rig, &claimer, "claim-1", 1, 1, "").await?;
    gate.client.batch_execute("ROLLBACK").await?;
    let once_released =
        claim_bounded(&rig, &claimer, "claim-2", 1, 1, &while_held.continuation).await?;

    assert_eq!(
        while_held.calls,
        Vec::<CallId>::new(),
        "the one pass the bound allows was spent on the stale entry"
    );
    let expected = format!(
        r#"{{"r":"{}","q":{{"{CREATE}":{{"default":{stale_at},"*":"e"}}}}}}"#,
        claimer.reg_id
    );
    assert!(
        is_json(&rig, &while_held.continuation, &expected).await?,
        "{} is not {expected}",
        while_held.continuation
    );
    assert_eq!(once_released.calls, vec![held]);
    let after = claim_bounded(&rig, &claimer, "claim-3", 1, 1, "").await?;
    assert_eq!(after.calls, vec![behind]);
    Ok(())
}

#[tokio::test]
async fn a_queue_that_holds_exactly_the_bound_of_passes_before_its_head_is_read_to_that_head_in_both_queues_of_an_op()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let claimer = registered_for(&rig, &[CREATE]).await?;
    for span in [1, 2] {
        queue_gone(&rig, CREATE, to_group("default", span)?).await?;
    }
    let of_group = queue_to(&rig, CREATE, to_group("default", 3)?).await?;
    for _ in 0..2 {
        queue_gone(&rig, CREATE, to_unassigned(None, None)?).await?;
    }
    let unassigned = queue_to(&rig, CREATE, to_unassigned(None, None)?).await?;

    let taken = claim_bounded(&rig, &claimer, "claim-1", 2, 2, "").await?;

    assert_eq!(taken.calls, vec![of_group, unassigned]);
    assert_eq!(
        taken.continuation, "",
        "no queue needed a pass beyond the bound"
    );
    Ok(())
}

#[tokio::test]
async fn a_queue_that_holds_one_more_pass_than_the_bound_stops_the_claim_there_while_the_other_queue_is_read()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let claimer = registered_for(&rig, &[CREATE]).await?;
    for span in [1, 2] {
        queue_gone(&rig, CREATE, to_group("default", span)?).await?;
    }
    let of_group = queue_to(&rig, CREATE, to_group("default", 3)?).await?;
    let mut stale = Vec::new();
    for _ in 0..3 {
        stale.push(queue_gone(&rig, CREATE, to_unassigned(None, None)?).await?);
    }
    let unassigned = queue_to(&rig, CREATE, to_unassigned(None, None)?).await?;
    let second_stale_at = position_of(&rig, &stale[1]).await?;

    let first = claim_bounded(&rig, &claimer, "claim-1", 2, 2, "").await?;
    let second = claim_bounded(&rig, &claimer, "claim-2", 2, 2, &first.continuation).await?;

    assert_eq!(first.calls, vec![of_group]);
    let expected = format!(
        r#"{{"r":"{}","q":{{"{CREATE}":{{"default":"e","*":{second_stale_at}}}}}}}"#,
        claimer.reg_id
    );
    assert!(
        is_json(&rig, &first.continuation, &expected).await?,
        "{} is not {expected}",
        first.continuation
    );
    assert_eq!(second.calls, vec![unassigned]);
    Ok(())
}

#[tokio::test]
async fn a_head_on_either_side_of_the_edge_of_a_window_of_the_queue_is_found_and_the_stale_entries_before_it_are_deleted()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let claimer = registered_for(&rig, &[CREATE]).await?;
    for (round, ahead) in [WINDOW - 1, WINDOW].into_iter().enumerate() {
        insert_gone(&rig, "default", ahead).await?;
        let head = queue_to(&rig, CREATE, to_group("default", 1)?).await?;

        let taken = claim_bounded(&rig, &claimer, &format!("claim-{round}"), 1, 256, "").await?;

        assert_eq!(taken.calls, vec![head], "with {ahead} entries before it");
        assert_eq!(taken.continuation, "");
        assert_eq!(
            invocations_left(&rig).await?,
            0,
            "with {ahead} entries before it"
        );
    }
    Ok(())
}

#[tokio::test]
async fn stale_entries_on_both_sides_of_the_edge_of_a_window_are_all_deleted_and_the_queue_reads_as_ended()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let claimer = registered_for(&rig, &[CREATE]).await?;
    insert_gone(&rig, "default", WINDOW + 2).await?;

    let taken = claim_bounded(&rig, &claimer, "claim-1", 1, 256, "").await?;

    assert_eq!(taken.calls, Vec::<CallId>::new());
    assert_eq!(taken.continuation, "");
    assert_eq!(invocations_left(&rig).await?, 0);
    Ok(())
}

#[tokio::test]
async fn a_window_of_entries_the_claim_passes_over_is_followed_by_the_entry_after_it_and_each_is_counted_once()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let claimer = registered_for(&rig, &[CREATE]).await?;
    let avoided = Some(SessionId::try_from("session-a")?);
    for _ in 0..WINDOW {
        queue_to(&rig, CREATE, to_unassigned(None, avoided.clone())?).await?;
    }
    let head = queue_to(&rig, CREATE, to_unassigned(None, None)?).await?;

    let taken = claim_bounded(&rig, &claimer, "claim-1", 1, 64, "").await?;

    assert_eq!(
        taken.calls,
        vec![head],
        "sixty-four passes, the most the bound allows, then the head"
    );
    assert_eq!(taken.continuation, "");
    Ok(())
}

#[tokio::test]
async fn a_head_that_cannot_be_taken_below_the_bound_is_passed_and_the_continuation_sits_past_it()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let claimer = registered_for(&rig, &[CREATE]).await?;
    let first_held = queue_to(&rig, CREATE, to_group("default", 1)?).await?;
    let second_held = queue_to(&rig, CREATE, to_group("default", 2)?).await?;
    let behind = queue_to(&rig, CREATE, to_group("default", 3)?).await?;
    let second_held_at = position_of(&rig, &second_held).await?;
    let gate = rig.gate().await?;
    lock_call(&gate, &rig, &first_held).await?;
    lock_call(&gate, &rig, &second_held).await?;
    lock_call(&gate, &rig, &behind).await?;

    let while_held = claim_bounded(&rig, &claimer, "claim-1", 1, 2, "").await?;
    gate.client.batch_execute("ROLLBACK").await?;
    let once_released =
        claim_bounded(&rig, &claimer, "claim-2", 1, 2, &while_held.continuation).await?;

    assert_eq!(while_held.calls, Vec::<CallId>::new());
    let expected = format!(
        r#"{{"r":"{}","q":{{"{CREATE}":{{"default":{second_held_at},"*":"e"}}}}}}"#,
        claimer.reg_id
    );
    assert!(
        is_json(&rig, &while_held.continuation, &expected).await?,
        "{} is not {expected}",
        while_held.continuation
    );
    assert_eq!(
        once_released.calls,
        vec![behind],
        "the chain continues past the two heads it passed, which only a claim from the head takes"
    );
    Ok(())
}

#[tokio::test]
async fn a_queue_a_claim_reads_without_passing_or_taking_anything_stays_where_the_continuation_left_it()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let claimer = registered_for(&rig, &[CREATE, CANCEL]).await?;
    let first = queue_to(&rig, CREATE, to_group("default", 1)?).await?;
    let cancel = queue_to(&rig, CANCEL, to_group("default", 2)?).await?;
    let left_for_later = queue_to(&rig, CREATE, to_group("default", 3)?).await?;
    let mut stale = Vec::new();
    for _ in 0..3 {
        stale.push(queue_gone(&rig, CREATE, to_unassigned(None, None)?).await?);
    }
    let first_at = position_of(&rig, &first).await?;
    let cancel_at = position_of(&rig, &cancel).await?;
    let first_stale_at = position_of(&rig, &stale[0]).await?;
    let second_stale_at = position_of(&rig, &stale[1]).await?;

    let one = claim_bounded(&rig, &claimer, "claim-1", 1, 1, "").await?;
    let two = claim_bounded(&rig, &claimer, "claim-2", 1, 1, &one.continuation).await?;

    assert_eq!(one.calls, vec![first]);
    let expected_first = format!(
        r#"{{"r":"{}","q":{{"{CREATE}":{{"default":{first_at},"*":{first_stale_at}}},"{CANCEL}":{{"*":"e"}}}}}}"#,
        claimer.reg_id
    );
    assert!(
        is_json(&rig, &one.continuation, &expected_first).await?,
        "{} is not {expected_first}",
        one.continuation
    );
    assert_eq!(two.calls, vec![cancel]);
    let expected_second = format!(
        r#"{{"r":"{}","q":{{"{CREATE}":{{"default":{first_at},"*":{second_stale_at}}},"{CANCEL}":{{"default":{cancel_at},"*":"e"}}}}}}"#,
        claimer.reg_id
    );
    assert!(
        is_json(&rig, &two.continuation, &expected_second).await?,
        "the queue of {left_for_later} was read and not left: {} is not {expected_second}",
        two.continuation
    );
    Ok(())
}
