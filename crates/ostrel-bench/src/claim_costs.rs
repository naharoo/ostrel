//! The claim-cost and members-share benchmarks: what the Backend's scripts ran for one claim, and for the read of the
//! registrations of an op, counted from the Backend's own command counters.

use std::time::{Duration, Instant};

use bytes::Bytes;
use ostrel_backend::types::{AttemptResult, DispatchSpec, Next, SessionId};
use ostrel_bench::claim_cost::{claim_window, measured, median_of, row_name, window_line};
use ostrel_bench::members_share::{RESPONDERS, share_line};
use ostrel_bench::samples::{Row, summarize};
use ostrel_bench::valkey_reading::{ReadingError, connect, info_over};
use ostrel_gateway_proto::identifiers::{AttemptNumber, AttemptRef, GroupName, OpId};
use ostrel_gateway_proto::ostrel::Dispatch;
use ostrel_values::NodeId;
use tokio::task::JoinSet;

use crate::costs::{admit_for_times, 
    SETUP_CONCURRENCY, backend_on, call_of, claim_of, finish_one, parsed, queue_for,
    registration_of, unassigned_for,
};
use crate::keyspace::{BackendKind, Keyspace};
use crate::rig::BenchError;
use ostrel_backend::Backend;
use std::io::Write as _;
use std::sync::Arc;

const CLAIMS_PER_COUNT: usize = 20;
const ADMISSIONS: usize = 30;
/// The scripts one claim runs: the claim itself.
const CLAIM_SCRIPTS: u64 = 1;
/// The scripts the read of the registrations of an op runs.
const MEMBERS_SCRIPTS: u64 = 1;
/// The scripts an admission and its dispatch run, one each.
const ADMISSION_SCRIPTS: u64 = 2;
const OP: &str = "acme.orders.v1.Orders/Create";

/// Why `name` is not measured on the Backend of `keys`, if it is not.
fn refused_on(keys: Keyspace<'_>, name: &str) -> Option<String> {
    match keys.kind {
        BackendKind::Postgres => ostrel_bench::postgres::skipped(name)
            .map(|reason| format!("`{name}` is not measured on Postgres: {reason}")),
        BackendKind::Redis => None,
    }
}

/// The report of the commands the Backend has run, read over one connection opened before the window.
async fn commandstats_reader(
    keys: Keyspace<'_>,
) -> Result<impl AsyncFn() -> Result<String, ReadingError> + use<>, BenchError> {
    let connection = connect(keys.url).await?;
    Ok(async move || info_over(&mut connection.clone(), "commandstats").await)
}

/// One claim, timed inside its window, by the registration the attempts it is counted among run under.
async fn timed_claim(
    backend: &dyn Backend,
    registration: &ostrel_backend::types::Registration,
    claim: &str,
) -> Result<(Duration, AttemptRef), BenchError> {
    let request = claim_of(registration, claim)?;
    let began = Instant::now();
    let claimed = backend.claim_invocations(request).await?;
    let took = began.elapsed();
    let [invocation] = claimed.invocations.as_slice() else {
        return Err(format!(
            "a claim took {} invocations, not one",
            claimed.invocations.len()
        )
        .into());
    };
    Ok((took, invocation.attempt_ref.clone()))
}

/// The attempt `attempt` ends, as its Responder's answer would end it, so that it runs no more.
async fn end_attempt(backend: &dyn Backend, attempt: &AttemptRef) -> Result<(), BenchError> {
    backend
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

/// How many attempts of `op` the Backend says run in `group` now.
async fn running_in(
    backend: &dyn Backend,
    op: &OpId,
    group: &GroupName,
) -> Result<u64, BenchError> {
    let groups = backend.members(op, &NodeId::generate()).await?;
    let found = groups
        .iter()
        .find(|info| &info.group == group)
        .ok_or_else(|| format!("the op lists no group `{group}`"))?;
    Ok(found.running_attempts)
}

/// The cost of one claim while 0 and each of `running` attempts of an op without a group limit run in its group.
pub(crate) async fn claim_cost(
    keys: Keyspace<'_>,
    running: &[usize],
) -> Result<Vec<Row>, BenchError> {
    if let Some(refusal) = refused_on(keys, "claim-cost") {
        return Err(refusal.into());
    }
    let read = commandstats_reader(keys).await?;
    let mut rows = Vec::new();
    for count in measured(running) {
        let backend = backend_on(keys, "claim-cost").await?;
        let op: OpId = parsed(OP)?;
        let group: GroupName = parsed("mine")?;
        let registration = registration_of(&group, &op, &SessionId::try_from("claimer")?);
        backend.register(registration.clone()).await?;
        let mut starting = JoinSet::new();
        for attempt in 0..count {
            let (backend, op, group, registration) = (
                Arc::clone(&backend),
                op.clone(),
                group.clone(),
                registration.clone(),
            );
            starting.spawn(async move {
                queue_for(backend.as_ref(), &op, unassigned_for(&group))
                    .await
                    .map_err(|error| error.to_string())?;
                let (took, _stays_running) = timed_claim(
                    backend.as_ref(),
                    &registration,
                    &format!("running-{attempt}"),
                )
                .await
                .map_err(|error| error.to_string())?;
                Ok::<_, String>(took)
            });
            if starting.len() >= SETUP_CONCURRENCY {
                finish_one(&mut starting).await?;
            }
        }
        while !starting.is_empty() {
            finish_one(&mut starting).await?;
        }
        let mut samples = Vec::with_capacity(CLAIMS_PER_COUNT);
        let mut windows = Vec::with_capacity(CLAIMS_PER_COUNT);
        for claim in 0..CLAIMS_PER_COUNT {
            let running = running_in(backend.as_ref(), &op, &group).await?;
            if running != count as u64 {
                return Err(format!(
                    "{running} attempts run in the group before measured claim {claim}, not the {count} of the row"
                )
                .into());
            }
            queue_for(backend.as_ref(), &op, unassigned_for(&group)).await?;
            let (window, claimed) = claim_window(
                CLAIM_SCRIPTS,
                &read,
                timed_claim(
                    backend.as_ref(),
                    &registration,
                    &format!("measured-{claim}"),
                ),
            )
            .await?;
            let (took, measured_attempt) = claimed?;
            end_attempt(backend.as_ref(), &measured_attempt).await?;
            samples.push(took);
            windows.push(window);
        }
        writeln!(std::io::stdout(), "{}", window_line(count, &windows)?)?;
        rows.push(summarize(&row_name(count), &samples, None)?);
    }
    Ok(rows)
}

/// Whether the op lists the one group its Responders form.
fn one_group(listed: usize) -> Result<(), BenchError> {
    if listed == 1 {
        return Ok(());
    }
    Err(format!("the op lists {listed} groups, not the one the Responders form").into())
}

/// The members read and the rest of an admission, each counted alone, with [`RESPONDERS`] Responders on the op.
pub(crate) async fn members_share(keys: Keyspace<'_>) -> Result<Vec<Row>, BenchError> {
    if let Some(refusal) = refused_on(keys, "members-share") {
        return Err(refusal.into());
    }
    let read = commandstats_reader(keys).await?;
    let backend = backend_on(keys, "members-share").await?;
    let op: OpId = parsed(OP)?;
    let group: GroupName = parsed("mine")?;
    for responder in 0..RESPONDERS {
        let session = SessionId::try_from(format!("responder-{responder}"))?;
        backend
            .register(registration_of(&group, &op, &session))
            .await?;
    }
    let asker = NodeId::generate();
    let (mut members, mut others, mut samples) = (Vec::new(), Vec::new(), Vec::new());
    for _ in 0..ADMISSIONS {
        let (window, took) = claim_window(MEMBERS_SCRIPTS, &read, async {
            let began = Instant::now();
            let listed = backend.members(&op, &asker).await?;
            Ok::<_, ostrel_backend::BackendError>((began.elapsed(), listed.len()))
        })
        .await?;
        let (took, listed) = took?;
        one_group(listed)?;
        members.push(window);
        samples.push(took);
        let call = call_of(&op, backend.now().await?, Dispatch::Unicast)?;
        let (window, admitted) = claim_window(ADMISSION_SCRIPTS, &read, async {
            let (_, deadline) = admit_for_times(backend.as_ref(), &call).await?;
            backend
                .dispatch(
                    &call.call_id,
                    DispatchSpec {
                        prefer: None,
                        target: unassigned_for(&group),
                        attempt: AttemptNumber::FIRST,
                        queue_expires_at: deadline,
                        avoid_session: None,
                        collect: None,
                    },
                )
                .await
                .map(drop)
        })
        .await?;
        admitted?;
        others.push(window);
    }
    writeln!(
        std::io::stdout(),
        "{}",
        share_line(&median_of(&members)?, &median_of(&others)?)?
    )?;
    Ok(vec![summarize(
        &format!("members read, {RESPONDERS} Responders"),
        &samples,
        None,
    )?])
}

#[cfg(test)]
#[path = "claim_costs_test.rs"]
mod claim_costs_test;
