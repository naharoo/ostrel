//! The listings of the call path against a real server: the calls listing's filters, state sets, `since`, cursor
//! and page truncation, the calls an expiry leaves out, and the live record of a dedup name.

use std::num::NonZeroU32;
use std::time::Duration;

use crate::admission::{START, at, call};
use crate::contention::{Rig, registration, rig};
use crate::queues::{claiming, to_group};
use ostrel_backend::types::{
    CallFilter, CallState, Cursor, DedupRecordState, DedupSpec, NewCall, Page, StateFilter,
};
use ostrel_backend::{Backend, BoxError};
use ostrel_gateway_proto::identifiers::{CallId, OpId};
use ostrel_values::NodeId;

const OTHER_OP: &str = "acme.orders.v1.Orders/Cancel";

fn page(limit: u32, after: Option<&CallId>) -> Result<Page, BoxError> {
    Ok(Page {
        after: after
            .map(|call_id| Cursor::try_from(call_id.to_string()))
            .transpose()?,
        limit: NonZeroU32::new(limit).ok_or("a limit above zero")?,
    })
}

fn of(op: &str, client: &str, tenant: &str) -> Result<NewCall, BoxError> {
    let mut new = call(None)?;
    let op: OpId = op.parse()?;
    new.record.op_id = op.to_string();
    new.record.contract = op.package().to_string();
    new.op = op;
    client.clone_into(&mut new.record.client_id);
    client.clone_into(&mut new.record.scope);
    tenant.clone_into(&mut new.record.tenant);
    Ok(new)
}

async fn admitted(rig: &Rig, new: &NewCall) -> Result<CallId, BoxError> {
    rig.backend.admit(new.clone()).await?;
    Ok(new.call_id)
}

fn sorted(mut ids: Vec<CallId>) -> Vec<CallId> {
    ids.sort_by_key(ToString::to_string);
    ids
}

async fn listed(rig: &Rig, filter: CallFilter) -> Result<Vec<CallId>, BoxError> {
    let all = rig.backend.calls(filter, page(100, None)?).await?;
    assert_eq!(all.next, None);
    Ok(all.items.iter().map(|item| item.call_id).collect())
}

async fn administer(rig: &Rig, sql: &str) -> Result<(), BoxError> {
    let admin = rig.connection().await?;
    admin
        .client
        .batch_execute(&sql.replace("{s}", &format!("\"{}\"", rig.schema)))
        .await?;
    Ok(())
}

#[tokio::test]
async fn the_calls_listing_narrows_by_op_client_and_tenant_alone_and_together()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let a = admitted(&rig, &of(crate::contention::OP, "client-a", "tenant-a")?).await?;
    let b = admitted(&rig, &of(crate::contention::OP, "client-b", "tenant-a")?).await?;
    let c = admitted(&rig, &of(OTHER_OP, "client-a", "tenant-b")?).await?;
    let d = admitted(&rig, &of(crate::contention::OP, "client-a", "tenant-b")?).await?;

    let everything = listed(&rig, CallFilter::default()).await?;
    let by_op = listed(
        &rig,
        CallFilter {
            op: Some(OTHER_OP.parse()?),
            ..CallFilter::default()
        },
    )
    .await?;
    let by_client = listed(
        &rig,
        CallFilter {
            client_id: Some("client-a".to_owned()),
            ..CallFilter::default()
        },
    )
    .await?;
    let by_tenant = listed(
        &rig,
        CallFilter {
            tenant: Some("tenant-b".to_owned()),
            ..CallFilter::default()
        },
    )
    .await?;
    let by_all = listed(
        &rig,
        CallFilter {
            op: Some(crate::contention::OP.parse()?),
            client_id: Some("client-a".to_owned()),
            tenant: Some("tenant-b".to_owned()),
            ..CallFilter::default()
        },
    )
    .await?;

    assert_eq!(
        (everything, by_op, by_client, by_tenant, by_all),
        (
            sorted(vec![a, b, c, d]),
            vec![c],
            sorted(vec![a, c, d]),
            sorted(vec![c, d]),
            vec![d]
        )
    );
    Ok(())
}

#[tokio::test]
async fn the_calls_listing_matches_each_state_alone_and_the_non_terminal_ones_together()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let claimer = registration(NodeId::generate())?;
    rig.backend.register(claimer.clone()).await?;
    let admitted_only = admitted(&rig, &call(None)?).await?;
    let waiting = admitted(&rig, &call(None)?).await?;
    rig.backend
        .wait_one(&waiting, at(START + 10_000_000)?, None)
        .await?;
    let queued = admitted(&rig, &call(None)?).await?;
    rig.backend
        .dispatch(&queued, to_group("elsewhere", 1)?)
        .await?;
    let running = admitted(&rig, &call(None)?).await?;
    rig.backend
        .dispatch(&running, to_group("default", 2)?)
        .await?;
    let taken = rig
        .backend
        .claim_invocations(claiming(&claimer, "claim-1", 1)?)
        .await?;
    assert_eq!(
        taken
            .invocations
            .iter()
            .map(|i| i.attempt_ref.call_id)
            .collect::<Vec<_>>(),
        vec![running]
    );
    let completed = admitted(&rig, &call(None)?).await?;
    administer(
        &rig,
        &format!("UPDATE {{s}}.calls SET state = 'COMPLETED' WHERE call_id = '{completed}'"),
    )
    .await?;

    let mut by_state = Vec::new();
    for state in [
        CallState::Admitted,
        CallState::Waiting,
        CallState::Queued,
        CallState::Running,
        CallState::Completed,
    ] {
        by_state.push(
            listed(
                &rig,
                CallFilter {
                    state: Some(StateFilter::Is(state)),
                    ..CallFilter::default()
                },
            )
            .await?,
        );
    }
    let non_terminal = listed(
        &rig,
        CallFilter {
            state: Some(StateFilter::NonTerminal),
            ..CallFilter::default()
        },
    )
    .await?;

    assert_eq!(
        by_state,
        vec![
            vec![admitted_only],
            vec![waiting],
            vec![queued],
            vec![running],
            vec![completed]
        ]
    );
    assert_eq!(
        non_terminal,
        sorted(vec![admitted_only, waiting, queued, running])
    );
    Ok(())
}

#[tokio::test]
async fn a_page_holds_its_limit_and_hands_out_a_cursor_only_when_one_more_call_follows()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let mut ids = Vec::new();
    for _ in 0..5 {
        ids.push(admitted(&rig, &call(None)?).await?);
    }
    let ids = sorted(ids);
    let all = |paged: &ostrel_backend::types::Paged<ostrel_backend::types::CallSummary>| {
        paged
            .items
            .iter()
            .map(|item| item.call_id)
            .collect::<Vec<_>>()
    };

    let first = rig
        .backend
        .calls(CallFilter::default(), page(2, None)?)
        .await?;
    let cursor = first.next.clone().ok_or("a cursor after the first page")?;
    let second = rig
        .backend
        .calls(CallFilter::default(), page(2, ids.get(1))?)
        .await?;
    let last = rig
        .backend
        .calls(CallFilter::default(), page(2, ids.get(3))?)
        .await?;
    let exactly = rig
        .backend
        .calls(CallFilter::default(), page(5, None)?)
        .await?;
    let one_short = rig
        .backend
        .calls(CallFilter::default(), page(4, None)?)
        .await?;
    let from_the_end = rig
        .backend
        .calls(CallFilter::default(), page(2, ids.get(4))?)
        .await?;

    assert_eq!(all(&first), ids[..2].to_vec());
    assert_eq!(
        cursor.as_str(),
        ids[1].to_string(),
        "the cursor is the last call of the page"
    );
    assert_eq!(
        (all(&second), second.next.is_some()),
        (ids[2..4].to_vec(), true)
    );
    assert_eq!((all(&last), last.next), (ids[4..].to_vec(), None));
    assert_eq!(
        (all(&exactly), exactly.next),
        (ids.clone(), None),
        "a page the calls just fill has no cursor"
    );
    assert_eq!(
        (all(&one_short), one_short.next.is_some()),
        (ids[..4].to_vec(), true)
    );
    assert_eq!((all(&from_the_end), from_the_end.next), (Vec::new(), None));
    Ok(())
}

#[tokio::test]
async fn the_calls_listing_leaves_out_a_call_from_the_instant_it_expires() -> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let expired_now = admitted(&rig, &call(None)?).await?;
    let expires_next_microsecond = admitted(&rig, &call(None)?).await?;
    let never_expires = admitted(&rig, &call(None)?).await?;
    administer(
        &rig,
        &format!(
            "UPDATE {{s}}.calls SET expires_at = {START} WHERE call_id = '{expired_now}'; \
             UPDATE {{s}}.calls SET expires_at = {} WHERE call_id = '{expires_next_microsecond}'",
            START + 1
        ),
    )
    .await?;

    let live = listed(&rig, CallFilter::default()).await?;

    assert_eq!(live, sorted(vec![expires_next_microsecond, never_expires]));
    Ok(())
}

fn keyed() -> Result<NewCall, BoxError> {
    let mut keyed = call(None)?;
    keyed.dedup = Some(DedupSpec::of("client-a", "key-1", [3; 32]));
    Ok(keyed)
}

#[tokio::test]
async fn a_dedup_record_is_live_while_its_window_has_not_passed_and_an_in_flight_one_has_its_call()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let op: OpId = crate::contention::OP.parse()?;
    let new = keyed()?;
    rig.backend.admit(new.clone()).await?;
    let read = || async { rig.backend.dedup_record(&op, "client-a", "key-1").await };

    let in_flight = read().await?.ok_or("an in-flight record")?;
    administer(
        &rig,
        &format!("DELETE FROM {{s}}.calls WHERE call_id = '{}'", new.call_id),
    )
    .await?;
    let in_flight_without_its_call = read().await?;
    administer(
        &rig,
        "UPDATE {s}.dedup_records SET state = 'COMPLETED', cached = true",
    )
    .await?;
    let completed_without_its_call = read().await?.ok_or("a completed record")?;
    administer(
        &rig,
        &format!("UPDATE {{s}}.dedup_records SET expires_at = {START}"),
    )
    .await?;
    let at_its_end = read().await?;
    administer(
        &rig,
        &format!("UPDATE {{s}}.dedup_records SET expires_at = {}", START + 1),
    )
    .await?;
    let just_before_its_end = read()
        .await?
        .ok_or("a record one microsecond from its end")?;

    assert_eq!(
        (in_flight.call_id, in_flight.state, in_flight.expires_at),
        (new.call_id, DedupRecordState::InFlight, None)
    );
    assert_eq!(in_flight_without_its_call, None);
    assert_eq!(
        completed_without_its_call.state,
        DedupRecordState::Completed { cached: true },
        "a completed record outlives its call"
    );
    assert_eq!(at_its_end, None);
    assert_eq!(just_before_its_end.expires_at, Some(at(START + 1)?));
    assert_eq!(
        rig.backend
            .dedup_record(&op, "client-a", "other-key")
            .await?,
        None
    );
    Ok(())
}
