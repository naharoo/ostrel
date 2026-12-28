//! Costs a node does not show from outside, measured in process against the Backend port on a Redis or a
//! Postgres of the size the other benchmarks use: a claim under a queue of invocations it must skip, and the read of a Broadcast's
//! branches.

use std::collections::{BTreeMap, BTreeSet};
use std::num::{NonZeroU32, NonZeroU64};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::keyspace::{BackendKind, Keyspace};
use bytes::Bytes;
use ostrel_backend::types::Retention;
use ostrel_backend::types::{
    Admission, AttemptResult, BranchTarget, ClaimId, ClaimRequest, CollectRule, DispatchSpec,
    NewCall, Next, Registration, SessionId, SpanId, Target,
};
use ostrel_backend::{Backend, BackendError};
use ostrel_backend_postgres::{PostgresBackend, PostgresSettings};
use ostrel_backend_redis::{KeyPrefix, RedisBackend, RedisSettings, RedisTarget};
use ostrel_bench::postgres::{SCHEMA_ID_LENGTH, schema_of};
use ostrel_gateway_proto::identifiers::{AttemptNumber, CallId, GroupName, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_gateway_proto::ostrel::{Delivery, Dispatch};
use ostrel_proto::ostrel::internal::v1::{CallRecordInit, PolicySnapshot};
use ostrel_values::{NodeId, Ts};
use tokio::task::JoinSet;

use std::fmt::Write as _;
use std::io::Write as _;

use crate::rig::BenchError;
use ostrel_bench::claim_chain::{ClaimChain, Step};
use ostrel_bench::samples::{Row, summarize};

pub(crate) const CALL_LIFETIME: Duration = Duration::from_hours(2);
const LEASE_TTL: Duration = Duration::from_hours(2);
const CONTENT_HASH: &str =
    "sha256:0000000000000000000000000000000000000000000000000000000000000001";
pub(crate) const SETUP_CONCURRENCY: usize = 16;
const CLAIMS_PER_DEPTH: usize = 30;
const READS_PER_STAGE: usize = 300;

pub(crate) const SKIPPED_INVOCATIONS: [usize; 4] = [0, 100, 1_000, 10_000];
pub(crate) const BRANCHES: [usize; 3] = [2, 8, 32];

pub(crate) fn parsed<T: std::str::FromStr>(text: &str) -> Result<T, BenchError>
where
    T::Err: std::error::Error + Send + Sync + 'static,
{
    Ok(text.parse::<T>()?)
}

/// A Backend of the benchmark `name` in a keyspace or a schema of its own, on the Backend `keys` is on.
pub(crate) async fn backend_on(
    keys: Keyspace<'_>,
    name: &str,
) -> Result<Arc<dyn Backend>, BenchError> {
    backend_with(keys, name, None).await
}

/// As [`backend_on`], keeping what `retention` says where it is given.
async fn backend_with(
    keys: Keyspace<'_>,
    name: &str,
    retention: Option<Retention>,
) -> Result<Arc<dyn Backend>, BenchError> {
    let id = CallId::generate().to_string();
    let pool = NonZeroU32::new(16).ok_or("a pool needs a connection")?;
    match keys.kind {
        BackendKind::Redis => {
            let settings = RedisSettings::new(
                RedisTarget::standalone(keys.url)?,
                KeyPrefix::new(keys.key_prefix(name, &id))?,
                pool,
                Duration::from_mins(10),
            )?;
            let settings = match retention {
                Some(retention) => settings.with_retention(retention),
                None => settings,
            };
            Ok(Arc::new(RedisBackend::connect(settings).await?))
        }
        BackendKind::Postgres => {
            let schema = schema_of(keys.prefix(), name, &schema_id(&id))?;
            let settings = || {
                let settings = PostgresSettings::new(
                    keys.url,
                    None,
                    schema.clone(),
                    pool,
                    Duration::from_mins(10),
                )?;
                Ok::<_, BenchError>(match retention {
                    Some(retention) => settings.with_retention(retention),
                    None => settings,
                })
            };
            let migrating = PostgresBackend::connect_for_migration(settings()?).await?;
            migrating.migrate(ostrel_backend::LAYOUT_VERSION).await?;
            drop(migrating);
            Ok(Arc::new(PostgresBackend::connect(settings()?).await?))
        }
    }
}

/// The last [`SCHEMA_ID_LENGTH`] letters and digits of `id`, lowercase: the end of an id is the part that differs
/// between ids made in the same millisecond.
fn schema_id(id: &str) -> String {
    let mut tail: Vec<char> = id
        .chars()
        .rev()
        .filter(char::is_ascii_alphanumeric)
        .take(SCHEMA_ID_LENGTH)
        .map(|letter| letter.to_ascii_lowercase())
        .collect();
    tail.reverse();
    tail.into_iter().collect()
}

/// Admits `call` and answers the admission time and the deadline its shard stamped on it.
pub(crate) async fn admit_for_times(
    backend: &dyn Backend,
    call: &NewCall,
) -> Result<(Ts, Ts), BackendError> {
    match backend.admit(call.clone()).await? {
        Admission::Admitted {
            admitted_at,
            deadline,
            ..
        } => Ok((admitted_at, deadline)),
        other @ (Admission::Attached { .. }
        | Admission::Conflict { .. }
        | Admission::Throttled { .. }) => Err(BackendError::Invalid {
            detail: format!("the benchmark call was not admitted: {other:?}"),
        }),
    }
}

pub(crate) fn call_of(
    op: &OpId,
    _admitted_at: Ts,
    dispatch: Dispatch,
) -> Result<NewCall, BenchError> {
    let call_id = CallId::generate();
    Ok(NewCall {
        forwarded_token: None,
        call_id,
        op: op.clone(),
        record: CallRecordInit {
            call_id: call_id.to_string(),
            op_id: op.to_string(),
            contract: op.package().to_string(),
            revision: 1,
            content_hash: CONTENT_HASH.to_owned(),
            exchange_pattern: ExchangePattern::RequestResponse.into(),
            policy: Some(PolicySnapshot {
                dispatch: dispatch.into(),
                delivery: Delivery::AtMostOnce.into(),
                timeout_ms: u64::try_from(CALL_LIFETIME.as_millis())?,
                result_retention_ms: 3_600_000,
                ..PolicySnapshot::default()
            }),
            tenant: "tenant-a".to_owned(),
            scope: "client-a".to_owned(),
            client_id: "client-a".to_owned(),
            request: b"request".to_vec(),
            forward: b"forward".to_vec(),
            metadata: b"metadata".to_vec(),
            caller_node: "caller-node".to_owned(),
            ..CallRecordInit::default()
        },
        timeout: CALL_LIFETIME,
        dispatch_grace: Duration::from_secs(5),
        dedup: None,
        quotas: Vec::new(),
        span_id: SpanId::try_from([1; 8])?,
    })
}

pub(crate) fn registration_of(group: &GroupName, op: &OpId, session: &SessionId) -> Registration {
    Registration {
        reg_id: ostrel_gateway_proto::identifiers::RegId::generate(),
        client_id: "client-a".to_owned(),
        session_id: session.clone(),
        node_id: NodeId::generate(),
        group: group.clone(),
        ops: vec![op.clone()],
        capacity: 4,
        labels: BTreeMap::new(),
        lease_ttl: LEASE_TTL,
        sdk: None,
    }
}

pub(crate) fn claim_of(
    registration: &Registration,
    claim: &str,
) -> Result<ClaimRequest, BenchError> {
    Ok(ClaimRequest {
        claim_id: ClaimId::try_from(claim)?,
        reg_id: registration.reg_id,
        session_id: registration.session_id.clone(),
        node_id: registration.node_id,
        max: 1,
        lease_ttl: LEASE_TTL,
        continuation: None,
    })
}

/// An invocation of the op's unassigned queue that only registrations of `group` may take.
pub(crate) fn unassigned_for(group: &GroupName) -> Target {
    Target::Unassigned {
        span_id: SpanId::from_nonzero(NonZeroU64::MIN),
        allowed_groups: Some(vec![group.clone()]),
    }
}

pub(crate) async fn queue_for(
    backend: &dyn Backend,
    op: &OpId,
    target: Target,
) -> Result<CallId, BenchError> {
    let call = call_of(op, backend.now().await?, Dispatch::Unicast)?;
    let (_, deadline) = admit_for_times(backend, &call).await?;
    backend
        .dispatch(
            &call.call_id,
            DispatchSpec {
                prefer: None,
                target,
                attempt: AttemptNumber::FIRST,
                queue_expires_at: deadline,
                avoid_session: None,
                collect: None,
            },
        )
        .await?;
    Ok(call.call_id)
}

/// A claim for one invocation behind `depth` invocations of the same op that its registration may not claim: they
/// wait in the op's unassigned queue for another group, and the one it takes was queued after them.
pub(crate) async fn claim_under_a_queue(keys: Keyspace<'_>) -> Result<Vec<Row>, BenchError> {
    let mut rows = Vec::new();
    for depth in SKIPPED_INVOCATIONS {
        let backend = backend_on(keys, "claim").await?;
        let op: OpId = parsed("acme.orders.v1.Orders/Create")?;
        let group: GroupName = parsed("mine")?;
        let elsewhere: GroupName = parsed("elsewhere")?;
        let registration = registration_of(&group, &op, &SessionId::try_from("claimer")?);
        backend.register(registration.clone()).await?;
        let mut queuing = JoinSet::new();
        for _ in 0..depth {
            let (backend, op, elsewhere) = (Arc::clone(&backend), op.clone(), elsewhere.clone());
            queuing.spawn(async move {
                queue_for(backend.as_ref(), &op, unassigned_for(&elsewhere))
                    .await
                    .map_err(|error| error.to_string())
            });
            if queuing.len() >= SETUP_CONCURRENCY {
                finish_one(&mut queuing).await?;
            }
        }
        while !queuing.is_empty() {
            finish_one(&mut queuing).await?;
        }
        let mut samples = Vec::new();
        let mut claims = Vec::new();
        for claim in 0..CLAIMS_PER_DEPTH {
            let _call = queue_for(backend.as_ref(), &op, unassigned_for(&group)).await?;
            let mut chain = ClaimChain::new();
            let mut request = claim_of(&registration, &format!("claim-{claim}-0"))?;
            loop {
                let started = Instant::now();
                let claimed = backend.claim_invocations(request.clone()).await?;
                let step = chain.record(
                    started.elapsed(),
                    claimed.invocations.len(),
                    claimed.continuation.is_some(),
                );
                match step {
                    Step::Taken => break,
                    Step::Continue => {
                        request =
                            claim_of(&registration, &format!("claim-{claim}-{}", chain.claims()))?;
                        request.continuation = claimed.continuation;
                    }
                    Step::TookMore(taken) => {
                        return Err(format!("a claim took {taken} invocations, not one").into());
                    }
                    Step::Nothing => {
                        return Err("the claims ended without taking the invocation".into());
                    }
                }
            }
            samples.push(chain.time());
            claims.push(chain.claims());
        }
        writeln!(
            std::io::stdout(),
            "claim under {depth} skipped invocations: claim scripts to reach the invocation {claims:?}"
        )?;
        rows.push(summarize(
            &format!("claim under {depth} skipped invocations"),
            &samples,
            None,
        )?);
    }
    Ok(rows)
}

pub(crate) async fn finish_one<T: Send + 'static>(
    queuing: &mut JoinSet<Result<T, String>>,
) -> Result<(), BenchError> {
    match queuing.join_next().await {
        Some(joined) => {
            let _queued = joined?.map_err(BenchError::from)?;
            Ok(())
        }
        None => Ok(()),
    }
}

/// The read of a Broadcast's branches that a watcher makes on each wake, for `BRANCHES` groups: with no branch
/// ended, with every branch but one ended and each of those already known to the reader (nothing new), and with
/// the same branches and none known (what the exclusion saves).
/// The dispatch of a Broadcast to `groups` that every branch of collects the results of.
fn broadcast_spec(groups: &[GroupName], queue_expires_at: Ts) -> DispatchSpec {
    DispatchSpec {
        prefer: None,
        target: Target::Broadcast {
            branches: groups
                .iter()
                .map(|group| BranchTarget {
                    group: group.clone(),
                    span_id: SpanId::from_nonzero(NonZeroU64::MIN),
                })
                .collect(),
        },
        attempt: AttemptNumber::FIRST,
        queue_expires_at,
        avoid_session: None,
        collect: Some(CollectRule::All),
    }
}

pub(crate) async fn branch_reads(keys: Keyspace<'_>) -> Result<Vec<Row>, BenchError> {
    let mut rows = Vec::new();
    for branches in BRANCHES {
        let backend = backend_on(keys, "branches").await?;
        let op: OpId = parsed("acme.alerts.v1.Alerts/Raise")?;
        let session = SessionId::try_from("responders")?;
        let groups: Vec<GroupName> = (0..branches)
            .map(|index| parsed(&format!("group{index}")))
            .collect::<Result<_, _>>()?;
        let registrations: Vec<Registration> = groups
            .iter()
            .map(|group| registration_of(group, &op, &session))
            .collect();
        for registration in &registrations {
            backend.register(registration.clone()).await?;
        }
        let call = call_of(&op, backend.now().await?, Dispatch::Broadcast)?;
        let (_, deadline) = admit_for_times(backend.as_ref(), &call).await?;
        backend
            .dispatch(&call.call_id, broadcast_spec(&groups, deadline))
            .await?;
        let nothing_ended = BTreeSet::new();
        rows.push(
            read_branches(
                backend.as_ref(),
                call.call_id,
                &nothing_ended,
                &format!("branch read, {branches} branches, none ended"),
            )
            .await?,
        );
        let mut ended = BTreeSet::new();
        for (index, (registration, group)) in registrations
            .iter()
            .zip(&groups)
            .take(branches - 1)
            .enumerate()
        {
            let invocations = backend
                .claim_invocations(claim_of(registration, &format!("claim-{index}"))?)
                .await?
                .invocations;
            let invocation = invocations.first().ok_or("a branch had nothing to claim")?;
            let _completion = backend
                .complete(
                    &invocation.attempt_ref,
                    AttemptResult::Ok {
                        result: Bytes::from_static(
                            b"a response of some size, as a handler answers",
                        ),
                    },
                    Next::Final,
                )
                .await?;
            ended.insert(group.to_string());
        }
        rows.push(
            read_branches(
                backend.as_ref(),
                call.call_id,
                &ended,
                &format!(
                    "branch read, {branches} branches, {} ended and known",
                    branches - 1
                ),
            )
            .await?,
        );
        rows.push(
            read_branches(
                backend.as_ref(),
                call.call_id,
                &nothing_ended,
                &format!(
                    "branch read, {branches} branches, {} ended and unknown",
                    branches - 1
                ),
            )
            .await?,
        );
    }
    Ok(rows)
}

async fn read_branches(
    backend: &dyn Backend,
    call_id: CallId,
    excluded: &BTreeSet<String>,
    name: &str,
) -> Result<Row, BenchError> {
    let mut samples = Vec::new();
    for _ in 0..READS_PER_STAGE {
        let started = Instant::now();
        let read = backend.branch_results(&call_id, excluded).await?;
        samples.push(started.elapsed());
        if read.is_none() {
            return Err("the call the branches were read of is unknown".into());
        }
    }
    Ok(summarize(name, &samples, None)?)
}

/// How many contracts the revision sweep is measured over.
pub(crate) const SWEPT_CONTRACTS: [usize; 3] = [1_000, 5_000, 20_000];
const SWEEPS_OF_NOTHING: usize = 20;

/// A Backend whose revision sweep keeps two revisions and deletes the ones a millisecond has passed over.
async fn sweeping_backend(keys: Keyspace<'_>) -> Result<Arc<dyn Backend>, BenchError> {
    backend_with(
        keys,
        "sweep",
        Some(Retention {
            audit: Duration::from_hours(1),
            revisions: NonZeroU32::new(2).ok_or("two revisions")?,
            revision_age: Duration::from_millis(1),
        }),
    )
    .await
}

/// The time of `sweep(Revisions)` over registries of `SWEPT_CONTRACTS` contracts of three revisions each: the run
/// that deletes the third-oldest revision of every contract, and then runs that find nothing to delete, which is
/// what a node's periodic sweep does nearly always.
pub(crate) async fn revision_sweeps(keys: Keyspace<'_>) -> Result<Vec<Row>, BenchError> {
    let mut rows = Vec::new();
    for contracts in SWEPT_CONTRACTS {
        let backend = sweeping_backend(keys).await?;
        backend.migrate(ostrel_backend::LAYOUT_VERSION).await?;
        let mut seq = ostrel_backend::types::Seq::ZERO;
        for number in 0..contracts {
            let package: ostrel_gateway_proto::identifiers::ContractPackage =
                format!("acme.sweep{number}.v1").parse()?;
            for revision in 0..3 {
                let content = format!("{number:06}{revision}");
                let digits = content.bytes().fold(String::new(), |mut digits, byte| {
                    let _written = write!(digits, "{byte:02x}");
                    digits
                });
                let write = ostrel_backend::types::RevisionWrite {
                    package: package.clone(),
                    content_hash: format!("sha256:{digits:0<64}").parse()?,
                    descriptor_set: Bytes::from(content.clone()),
                    pushed_by: "bench".to_owned(),
                    forced: false,
                    change_summary: String::new(),
                };
                match backend.put_revision(write, seq).await? {
                    ostrel_backend::types::PutRevision::Written { seq: written, .. } => {
                        seq = written;
                    }
                    refused @ (ostrel_backend::types::PutRevision::Unchanged { .. }
                    | ostrel_backend::types::PutRevision::SeqMismatch { .. }) => {
                        return Err(format!("a push was not written: {refused:?}").into());
                    }
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        let batch = u32::try_from(contracts)?;
        let began = Instant::now();
        let deleted = backend
            .sweep(ostrel_backend::types::SweepKind::Revisions, batch)
            .await?;
        let deleting = began.elapsed();
        if deleted != u64::from(batch) {
            return Err(format!("the sweep deleted {deleted} of {batch} revisions").into());
        }
        let mut idle = Vec::with_capacity(SWEEPS_OF_NOTHING);
        for _ in 0..SWEEPS_OF_NOTHING {
            let began = Instant::now();
            let found = backend
                .sweep(ostrel_backend::types::SweepKind::Revisions, batch)
                .await?;
            idle.push(began.elapsed());
            if found != 0 {
                return Err(format!("a sweep found {found} to delete after the sweep").into());
            }
        }
        rows.push(summarize(
            &format!("revision sweep that deletes one of each of {contracts} contracts"),
            &[deleting],
            None,
        )?);
        rows.push(summarize(
            &format!("revision sweep that finds nothing, {contracts} contracts"),
            &idle,
            None,
        )?);
    }
    Ok(rows)
}
