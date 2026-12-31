//! The windows the transactions of the adapter leave between a read and the write after it, each held open at the
//! point where the rival lands: a transaction on a second connection is the gate, the call under test is seen
//! waiting for it in the server's activity view, and the rival goes through while it waits.

use std::sync::Arc;
use std::time::Duration;

use crate::admission::{START, call};
use crate::call_ends::{broadcast, to_both_regions};
use crate::contention::{CONDITION_WITHIN, Rig, done, op, registration, rig};
use crate::queues::{calls_of, claiming, lock_call, queued, to_group};
use crate::support::{self, NEWEST};
use ostrel_backend::types::{
    AuditEvent, AuditFilter, Channel, Event, EventStream, Page, QueueGroup, Seq, SweepKind,
    Transition,
};
use ostrel_backend::{Backend, BackendError, BoxError, CLAIM_REPLAY_WINDOW, LAYOUT_VERSION};
use ostrel_backend_postgres::PostgresBackend;
use ostrel_gateway_proto::identifiers::{CallId, GroupName};
use ostrel_values::{NodeId, Ts};
use prost::Message as _;
use tokio::task::JoinHandle;

fn region(group: &str) -> Result<ostrel_backend::types::Registration, BoxError> {
    let mut responder = registration(NodeId::generate())?;
    responder.group = group.parse::<GroupName>()?;
    Ok(responder)
}

async fn next(events: &mut EventStream) -> Result<Event, BoxError> {
    let arrived = tokio::time::timeout(
        CONDITION_WITHIN,
        std::future::poll_fn(|cx| events.as_mut().poll_next(cx)),
    )
    .await?;
    arrived.ok_or_else(|| "the subscription ended".into())
}

/// A Broadcast to the groups `eu` and `us` whose branches both wait in their queues, and a responder in each:
/// the `us` claimer comes while the `eu` claim, held open after it took the call row, is at work.
#[tokio::test]
async fn a_claim_that_passes_the_sibling_branch_of_a_broadcast_for_the_call_row_another_claim_holds_is_woken_when_that_claim_ends()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(60)).await?;
    let (eu, us) = (region("eu")?, region("us")?);
    rig.backend.register(eu.clone()).await?;
    rig.backend.register(us.clone()).await?;
    let new = broadcast()?;
    rig.backend.admit(new.clone()).await?;
    let dispatched = rig
        .backend
        .dispatch(&new.call_id, to_both_regions(1)?)
        .await?;
    assert!(
        matches!(dispatched, Transition::Applied(_)),
        "{dispatched:?}"
    );
    let queue = |group: &str| -> Result<Channel, BoxError> {
        Ok(Channel::Queue {
            op: op()?,
            group: QueueGroup::Group(group.parse()?),
        })
    };
    let mut events = rig
        .backend
        .subscribe(&[queue("eu")?, queue("us")?, Channel::Contracts])
        .await?;
    let gate = rig.gate().await?;
    let watcher = rig.watcher().await?;
    gate.client
        .batch_execute(&format!(
            "SELECT 1 FROM \"{}\".expiry WHERE kind = 'Queue' AND subject = '{}|eu|1' FOR UPDATE",
            rig.schema, new.call_id
        ))
        .await?;
    let mut first: JoinHandle<Result<_, BackendError>> = {
        let backend = Arc::clone(&rig.backend);
        let request = claiming(&eu, "claim-eu", 1)?;
        tokio::spawn(async move { backend.claim_invocations(request).await })
    };
    rig.until_waiting_in(&watcher, "claim_invocations", &mut first)
        .await?;

    let while_the_first_is_open = rig
        .backend
        .claim_invocations(claiming(&us, "claim-us-1", 1)?)
        .await?;
    gate.client.batch_execute("ROLLBACK").await?;
    let first = done(first).await??;
    rig.backend
        .notify(
            Channel::Contracts,
            Event::ContractsChanged { seq: Seq::from(1) },
        )
        .await?;
    let mut woken = Vec::new();
    loop {
        match next(&mut events).await? {
            Event::ContractsChanged { .. } => break,
            event @ Event::Enqueued { .. } => woken.push(event),
            Event::MembershipChanged { .. }
            | Event::CallChanged { .. }
            | Event::CancelAttempt { .. }
            | Event::StreamActivity { .. }
            | Event::Delivery(_) => {}
        }
    }
    let once_woken = rig
        .backend
        .claim_invocations(claiming(&us, "claim-us-2", 1)?)
        .await?;

    assert_eq!(calls_of(&while_the_first_is_open), Vec::<CallId>::new());
    assert_eq!(calls_of(&first), vec![new.call_id]);
    assert_eq!(
        woken,
        vec![Event::Enqueued {
            op: op()?,
            group: QueueGroup::Group("us".parse()?),
        }],
        "the claim of the eu branch wakes the claimers of the us queue, and of no queue whose branch it took"
    );
    assert_eq!(calls_of(&once_woken), vec![new.call_id]);
    Ok(())
}

async fn database_time_rig(command_timeout: Duration) -> Result<Rig, BoxError> {
    let running = support::start(support::Variant::Plain, NEWEST).await?;
    let schema = format!("windows_{}", uuid::Uuid::now_v7().simple());
    let backend =
        PostgresBackend::connect(running.settings_within(&schema, command_timeout)?).await?;
    backend.migrate(LAYOUT_VERSION).await?;
    Ok(Rig {
        running,
        schema,
        clock: Arc::new(ostrel_backend::ManualClock::new(Ts::try_from(START)?)),
        backend: Arc::new(backend),
    })
}

async fn admitted_now(rig: &Rig) -> Result<CallId, BoxError> {
    let new = call(None)?;
    rig.backend.admit(new.clone()).await?;
    Ok(new.call_id)
}

async fn real_time_spec(rig: &Rig) -> Result<ostrel_backend::types::DispatchSpec, BoxError> {
    let mut spec = to_group("default", 1)?;
    spec.queue_expires_at = Ts::try_from(rig.backend.now().await?.unix_micros() + 30_000_000)?;
    Ok(spec)
}

async fn queue_order(rig: &Rig) -> Result<Vec<String>, BoxError> {
    let reader = rig.watcher().await?;
    let rows = reader
        .client
        .query_typed(
            &format!(
                "SELECT call_id FROM \"{}\".invocations ORDER BY enqueued_at, inv_id",
                rig.schema
            ),
            &[],
        )
        .await?;
    Ok(rows.iter().map(|row| row.get::<_, String>(0)).collect())
}

#[tokio::test]
async fn an_invocation_whose_dispatch_waited_for_its_call_is_queued_after_the_one_queued_while_it_waited()
-> Result<(), BoxError> {
    let rig = database_time_rig(Duration::from_secs(60)).await?;
    let late = admitted_now(&rig).await?;
    let meanwhile = admitted_now(&rig).await?;
    let gate = rig.gate().await?;
    let watcher = rig.watcher().await?;
    lock_call(&gate, &rig, &late).await?;
    let mut waiting: JoinHandle<Result<Transition, BackendError>> = {
        let backend = Arc::clone(&rig.backend);
        let spec = real_time_spec(&rig).await?;
        tokio::spawn(async move { backend.dispatch(&late, spec).await })
    };
    rig.until_waiting_in(&watcher, "dispatch_call", &mut waiting)
        .await?;

    let queued_meanwhile = rig
        .backend
        .dispatch(&meanwhile, real_time_spec(&rig).await?)
        .await?;
    gate.client.batch_execute("ROLLBACK").await?;
    let queued_late = done(waiting).await??;

    assert!(matches!(queued_meanwhile, Transition::Applied(_)));
    assert!(matches!(queued_late, Transition::Applied(_)));
    assert_eq!(
        queue_order(&rig).await?,
        vec![meanwhile.to_string(), late.to_string()],
        "a chain of continuations that read past the invocation queued meanwhile still reads the late one"
    );
    Ok(())
}

async fn claim_rows(rig: &Rig) -> Result<i64, BoxError> {
    rig.count(&format!("SELECT count(*) FROM \"{}\".claims", rig.schema))
        .await
}

fn claim_lock_statement(rig: &Rig, claim_id: &str) -> String {
    format!(
        "SELECT pg_advisory_xact_lock(hashtextextended('\"{}\".claim:{claim_id}', 0))",
        rig.schema
    )
}

/// The command timeout the rigs of the claim-row windows run on.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(5);
/// What a sweep keeps a claim row for past the replay window: twice the command timeout, the longest a
/// transaction that read its time at its start can still be at work.
const CLAIM_ROW_MARGIN: Duration = COMMAND_TIMEOUT.saturating_mul(2);

#[tokio::test]
async fn a_claim_row_a_resend_in_flight_is_inside_the_window_of_survives_a_sweep_whose_clock_is_later()
-> Result<(), BoxError> {
    let rig = rig(COMMAND_TIMEOUT).await?;
    let mut registered = region("default")?;
    registered.lease_ttl = Duration::from_secs(600);
    rig.backend.register(registered.clone()).await?;
    let claimed_first = queued(&rig, 1).await?;
    let waiting_after = queued(&rig, 2).await?;
    let first = rig
        .backend
        .claim_invocations(claiming(&registered, "claim-1", 1)?)
        .await?;
    let gate = rig.gate().await?;
    let watcher = rig.watcher().await?;
    gate.client
        .batch_execute(&claim_lock_statement(&rig, "claim-1"))
        .await?;
    rig.clock.advance(
        CLAIM_REPLAY_WINDOW
            .checked_sub(Duration::from_secs(1))
            .ok_or("a window longer than a second")?,
    )?;
    let mut resend: JoinHandle<Result<_, BackendError>> = {
        let backend = Arc::clone(&rig.backend);
        let request = claiming(&registered, "claim-1", 1)?;
        tokio::spawn(async move { backend.claim_invocations(request).await })
    };
    rig.until_waiting_in(&watcher, "claim_invocations", &mut resend)
        .await?;

    rig.clock.advance(Duration::from_secs(2))?;
    let swept = rig.backend.sweep(SweepKind::Calls, 10).await?;
    let rows_after_the_sweep = rig
        .count(&format!("SELECT count(*) FROM \"{}\".claims", rig.schema))
        .await?;
    gate.client.batch_execute("ROLLBACK").await?;
    let resend = done(resend).await??;

    assert_eq!(calls_of(&first), vec![claimed_first]);
    assert_eq!(swept, 0);
    assert_eq!(rows_after_the_sweep, 1);
    assert_eq!(
        calls_of(&resend),
        vec![claimed_first],
        "the claim sent again is answered as the first was, not claimed afresh (it would take {waiting_after})"
    );
    Ok(())
}

#[tokio::test]
async fn a_claim_row_is_swept_exactly_when_the_replay_window_and_the_longest_transaction_in_flight_have_passed()
-> Result<(), BoxError> {
    let rig = rig(COMMAND_TIMEOUT).await?;
    let registered = region("default")?;
    rig.backend.register(registered.clone()).await?;
    queued(&rig, 1).await?;
    rig.backend
        .claim_invocations(claiming(&registered, "claim-1", 1)?)
        .await?;

    rig.clock.advance(
        (CLAIM_REPLAY_WINDOW + CLAIM_ROW_MARGIN)
            .checked_sub(Duration::from_micros(1))
            .ok_or("a window longer than a microsecond")?,
    )?;
    rig.backend.sweep(SweepKind::Calls, 10).await?;
    let one_microsecond_short = claim_rows(&rig).await?;
    rig.clock.advance(Duration::from_micros(1))?;
    rig.backend.sweep(SweepKind::Calls, 10).await?;
    let at_the_end = claim_rows(&rig).await?;

    assert_eq!((one_microsecond_short, at_the_end), (1, 0));
    Ok(())
}

fn audit_event(id: &str, at_unix_us: i64) -> AuditEvent {
    AuditEvent {
        id: id.to_owned(),
        action: "contract.pushed".to_owned(),
        at_unix_us,
        ..AuditEvent::default()
    }
}

/// Seeds an event with the seq and millisecond of an append, as two appends that overlapped leave them.
async fn seeded(rig: &Rig, seq: i64, appended_ms: i64, event: &AuditEvent) -> Result<(), BoxError> {
    let writer = rig.watcher().await?;
    writer
        .client
        .execute(
            &format!(
                "INSERT INTO \"{}\".audit (seq, appended_ms, at_us, action, payload) \
                 OVERRIDING SYSTEM VALUE VALUES ($1, $2, $3, $4, $5)",
                rig.schema
            ),
            &[
                &seq,
                &appended_ms,
                &event.at_unix_us,
                &event.action,
                &event.encode_to_vec(),
            ],
        )
        .await?;
    Ok(())
}

/// The ids the audit listing answers, newest first, for events dated `oldest_ms` plus the future bound and later,
/// after two appends that overlapped: the one that began at `y_ms` took seq 11, the one that began five
/// milliseconds later took seq 10. The first is dated before the listing's `since` and so is never listed.
async fn listed_after_overlapping_appends(oldest_after_y_ms: i64) -> Result<Vec<String>, BoxError> {
    let rig = database_time_rig(Duration::from_secs(2)).await?;
    let y_ms = rig.backend.now().await?.unix_micros() / 1000 - 1_000;
    let x_ms = y_ms + 5;
    let since_us = (y_ms + oldest_after_y_ms + 60_000) * 1000;
    seeded(&rig, 10, x_ms, &audit_event("later-started", since_us)).await?;
    seeded(
        &rig,
        11,
        y_ms,
        &audit_event("earlier-started", since_us - 1),
    )
    .await?;
    let listed = rig
        .backend
        .audit(
            AuditFilter {
                since: Some(Ts::try_from(since_us)?),
                ..AuditFilter::default()
            },
            Page {
                after: None,
                limit: std::num::NonZeroU32::new(10).ok_or("a limit")?,
            },
        )
        .await?;
    Ok(listed.items.into_iter().map(|item| item.id).collect())
}

#[tokio::test]
async fn an_audit_listing_whose_oldest_millisecond_is_that_of_the_earlier_started_append_still_lists_the_later_started_one()
-> Result<(), BoxError> {
    assert_eq!(
        listed_after_overlapping_appends(0).await?,
        ["later-started"]
    );
    Ok(())
}

#[tokio::test]
async fn an_audit_listing_whose_oldest_millisecond_is_before_the_earlier_started_append_still_lists_the_later_started_one()
-> Result<(), BoxError> {
    assert_eq!(
        listed_after_overlapping_appends(-100).await?,
        ["later-started"]
    );
    Ok(())
}

#[tokio::test]
async fn an_audit_listing_whose_oldest_millisecond_is_after_the_earlier_started_append_lists_the_later_started_one()
-> Result<(), BoxError> {
    assert_eq!(
        listed_after_overlapping_appends(1).await?,
        ["later-started"]
    );
    Ok(())
}
