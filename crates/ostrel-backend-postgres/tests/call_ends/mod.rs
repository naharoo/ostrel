//! What the end of a call, a branch or an attempt nobody claimed reports, read back through the Backend.

use std::time::Duration;

use crate::admission::{START, at, call};
use crate::contention::rig;
use crate::queues::to_group;
use ostrel_backend::types::{
    BranchTarget, CallSelector, CancelRequest, CancelResult, CollectRule, DispatchSpec, LedTo,
    NewCall, Next, Resolve, ResolveReason, ResolveTarget, SpanId, Target, Transition,
};
use ostrel_backend::{Backend, BoxError, Clock};
use ostrel_gateway_proto::identifiers::{AttemptNumber, GroupName};
use ostrel_gateway_proto::ostrel::Dispatch;
use ostrel_gateway_proto::ostrel::gateway::v1::{Outcome, OutcomeCode};
use ostrel_values::Ts;

pub(crate) fn broadcast() -> Result<NewCall, BoxError> {
    let mut broadcast = call(None)?;
    if let Some(policy) = broadcast.record.policy.as_mut() {
        policy.dispatch = Dispatch::Broadcast.into();
    }
    Ok(broadcast)
}

pub(crate) fn to_both_regions(attempt: u32) -> Result<DispatchSpec, BoxError> {
    to_both_regions_collecting(attempt, CollectRule::All)
}

pub(crate) fn to_both_regions_collecting(
    attempt: u32,
    rule: CollectRule,
) -> Result<DispatchSpec, BoxError> {
    let mut branches = Vec::new();
    for (index, name) in ["eu", "us"].iter().enumerate() {
        branches.push(BranchTarget {
            group: name.parse::<GroupName>()?,
            span_id: SpanId::try_from([u8::try_from(index)? + 1; 8])?,
        });
    }
    Ok(DispatchSpec {
        target: Target::Broadcast { branches },
        attempt: AttemptNumber::try_from(attempt)?,
        queue_expires_at: at(START + 30_000_000)?,
        avoid_session: None,
        collect: Some(rule),
        prefer: None,
    })
}

fn cancel_request() -> CancelRequest {
    CancelRequest {
        reason: "no longer wanted".to_owned(),
        by: "test".to_owned(),
    }
}

#[tokio::test]
async fn a_cancel_of_a_broadcast_that_backed_off_before_its_dispatch_answers_no_retry()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let new = broadcast()?;
    rig.backend.admit(new.clone()).await?;
    let retry_at = Ts::try_from(rig.clock.now().unix_micros() + 1_000_000)?;
    let backed_off = rig
        .backend
        .resolve(Resolve {
            reason: ResolveReason::Fail {
                outcome: Outcome {
                    code: OutcomeCode::NoResponders.into(),
                    ..Outcome::default()
                },
            },
            target: ResolveTarget::Unclaimed {
                call_id: new.call_id,
                attempt: AttemptNumber::try_from(1)?,
            },
            next: Next::RetryAt(retry_at),
        })
        .await?;
    assert!(
        matches!(backed_off, Transition::Applied(_)),
        "{backed_off:?}"
    );
    rig.clock.advance(Duration::from_secs(2))?;
    let dispatched = rig
        .backend
        .dispatch(&new.call_id, to_both_regions(2)?)
        .await?;
    assert!(
        matches!(dispatched, Transition::Applied(_)),
        "{dispatched:?}"
    );

    let cancelled = rig
        .backend
        .cancel(CallSelector::CallId(new.call_id), cancel_request())
        .await?;

    let CancelResult::Finished { moved, .. } = cancelled else {
        return Err(format!("{cancelled:?}").into());
    };
    assert_eq!(moved.call.led_to, LedTo::Nothing);
    Ok(())
}

#[tokio::test]
async fn the_end_of_an_attempt_nobody_claimed_names_no_call_in_the_record() -> Result<(), BoxError>
{
    let rig = rig(Duration::from_secs(30)).await?;
    let new = call(None)?;
    rig.backend.admit(new.clone()).await?;
    rig.backend
        .dispatch(&new.call_id, to_group("default", 1)?)
        .await?;
    rig.backend
        .cancel(CallSelector::CallId(new.call_id), cancel_request())
        .await?;

    let record = rig.backend.call(&new.call_id).await?.ok_or("no record")?;

    let ends: Vec<Outcome> = record
        .branches
        .iter()
        .flat_map(|branch| branch.dispatched.iter())
        .filter_map(|attempt| attempt.unclaimed_end.as_ref())
        .map(|end| end.outcome.clone())
        .collect();
    assert_eq!(ends.len(), 1);
    assert_eq!(ends[0].code(), OutcomeCode::Cancelled);
    assert_eq!(ends[0].call_id, "");
    Ok(())
}

/// The positions the adapter reads a moved row's columns at, each with the column the database declares there.
const MOVED_COLUMNS: [(usize, &str); 12] = [
    (0, "tag"),
    (3, "call_id"),
    (4, "left_state"),
    (11, "out_code"),
    (15, "led_kind"),
    (20, "led_attempt"),
    (22, "led_group"),
    (23, "is_final"),
    (24, "detail"),
    (25, "branch"),
    (28, "phase_left"),
    (33, "a_details"),
];

/// The attributes of the composite type of a moved row, as a query over the catalogue.
fn moved_attributes(rig: &crate::contention::Rig, condition: &str) -> String {
    format!(
        "SELECT {condition} FROM pg_attribute a JOIN pg_type t ON t.typrelid = a.attrelid \
         JOIN pg_namespace n ON n.oid = t.typnamespace \
         WHERE n.nspname = '{}' AND t.typname = 'moved_t' AND a.attnum > 0 AND NOT a.attisdropped",
        rig.schema
    )
}

#[tokio::test]
async fn the_columns_of_a_moved_row_stand_where_the_adapter_reads_them() -> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;

    for (position, name) in MOVED_COLUMNS {
        let at = rig
            .count(&format!(
                "{} AND a.attname = '{name}'",
                moved_attributes(&rig, "(a.attnum - 1)::bigint")
            ))
            .await?;
        assert_eq!(at, i64::try_from(position)?, "{name}");
    }
    assert_eq!(rig.count(&moved_attributes(&rig, "count(*)")).await?, 34);
    Ok(())
}
