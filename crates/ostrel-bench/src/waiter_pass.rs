//! The pass a node makes over the calls that wait for a Responder, measured in process against the Backend port with
//! the dispatch of `ostrel-core`: the waiters of a full node against the lease the pass renews.

use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ostrel_backend::SystemClock;
use ostrel_backend::types::GroupLimits;
use ostrel_config::HousekeepingConfig;
use ostrel_core::admission::AdmittedCall;
use ostrel_core::dispatch::{
    DispatchPlan, DispatchableCall, Dispatched, Dispatcher, GroupDraw, GroupSelection, WAITER_CAP,
    Waiters,
};
use ostrel_core::node_clock::NodeClock;
use ostrel_gateway_proto::identifiers::OpId;
use ostrel_gateway_proto::ostrel::Dispatch;
use ostrel_gateway_proto::ostrel::group_selection::Mode;
use ostrel_proto::ostrel::internal::v1::policy_snapshot;
use ostrel_values::NodeId;
use tokio::task::JoinSet;

use crate::costs::{CALL_LIFETIME, SETUP_CONCURRENCY, backend_on, call_of, finish_one, parsed};
use crate::keyspace::Keyspace;
use crate::rig::BenchError;
use ostrel_bench::samples::{Row, summarize};

const WAIT_FOR_RESPONDER: Duration = Duration::from_hours(1);
const PASSES: usize = 7;

pub(crate) const WAITING_CALLS: [usize; 3] = [100, 1_000, WAITER_CAP];

/// A pass over `WAITING_CALLS` waiting calls of one op that has no group, `PASSES` passes each, with the node's
/// default housekeeping: the lease a pass renews is two recheck intervals.
pub(crate) async fn waiter_passes(keys: Keyspace<'_>) -> Result<Vec<Row>, BenchError> {
    let housekeeping = HousekeepingConfig::default();
    let mut rows = Vec::new();
    for waiting in WAITING_CALLS {
        let backend = backend_on(keys, "waiters").await?;
        let op: OpId = parsed("acme.orders.v1.Orders/Patient")?;
        let clock = Arc::new(NodeClock::sync(Arc::new(SystemClock), backend.as_ref()).await?);
        let waiters = Arc::new(Waiters::new(WAITER_CAP));
        let mut making = JoinSet::new();
        for _ in 0..waiting {
            let (backend, clock, waiters, op, housekeeping) = (
                Arc::clone(&backend),
                Arc::clone(&clock),
                Arc::clone(&waiters),
                op.clone(),
                housekeeping.clone(),
            );
            making.spawn(async move {
                let dispatcher = Dispatcher::new(
                    backend.as_ref(),
                    &clock,
                    NodeId::generate(),
                    &housekeeping,
                    GroupDraw::UNIFORM,
                )
                .holding(&waiters);
                make_wait(backend.as_ref(), &dispatcher, &op)
                    .await
                    .map_err(|error| error.to_string())
            });
            if making.len() >= SETUP_CONCURRENCY {
                finish_one(&mut making).await?;
            }
        }
        while !making.is_empty() {
            finish_one(&mut making).await?;
        }
        let dispatcher = Dispatcher::new(
            backend.as_ref(),
            &clock,
            NodeId::generate(),
            &housekeeping,
            GroupDraw::UNIFORM,
        )
        .holding(&waiters);
        let mut samples = Vec::new();
        for _ in 0..PASSES {
            let started = Instant::now();
            dispatcher.renew_waiters().await;
            samples.push(started.elapsed());
        }
        rows.push(summarize(
            &format!("waiter pass over {waiting} waiting calls"),
            &samples,
            None,
        )?);
    }
    Ok(rows)
}

/// The two recheck intervals of a waiter's lease, which a pass over a full node must be shorter than.
pub(crate) fn lease() -> Duration {
    HousekeepingConfig::default()
        .wait_recheck_interval
        .as_duration()
        .saturating_mul(2)
}

async fn make_wait(
    backend: &dyn ostrel_backend::Backend,
    dispatcher: &Dispatcher<'_>,
    op: &OpId,
) -> Result<(), BenchError> {
    let mut new = call_of(op, backend.now().await?, Dispatch::Unicast)?;
    let snapshot = new
        .record
        .policy
        .as_mut()
        .ok_or("a benchmark call has a policy")?;
    snapshot.group_selection = Some(policy_snapshot::GroupSelection {
        prefer_instance_labels: std::collections::HashMap::new(),
        prefer_instance_wait_ms: 0,
        mode: Mode::Any.into(),
        preferred: Vec::new(),
        target: None,
    });
    snapshot.wait_for_responder_ms = u64::try_from(WAIT_FOR_RESPONDER.as_millis())?;
    let admitted_at = backend.now().await?;
    backend.admit(new.clone()).await?;
    let admitted = AdmittedCall {
        prefer: None,
        call_id: new.call_id,
        op: op.clone(),
        revision: 1,
        admitted_at,
        deadline: new.deadline,
        effective_timeout: CALL_LIFETIME,
        effective_wait_for_responder: WAIT_FOR_RESPONDER,
        effective_max_attempts: 1,
        effective_attempt_timeout: None,
        attached: false,
        deprecated: false,
        selection: GroupSelection::Any,
        group_limits: GroupLimits::default(),
        plan: DispatchPlan::Unicast,
        exchange_pattern: ExchangePattern::RequestResponse,
        up_window: None,
        up_judge: None,
        log_trace: None,
        tenant: String::new(),
        encrypt_payloads: false,
    };
    match dispatcher
        .dispatch(&DispatchableCall::admitted(&admitted)?)
        .await?
    {
        Dispatched::Waiting { .. } => Ok(()),
        other @ (Dispatched::Queued { .. }
        | Dispatched::Claimed { .. }
        | Dispatched::Failed(_)
        | Dispatched::Retried(_)
        | Dispatched::Broadcast { .. }
        | Dispatched::QueuedUnassigned { .. }
        | Dispatched::Stale) => {
            Err(format!("a call with no group to go to was dispatched as {other:?}").into())
        }
    }
}
