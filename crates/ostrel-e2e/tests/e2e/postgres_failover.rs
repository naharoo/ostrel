//! A failover of the Postgres primary, end to end: the nodes list a primary and a standby in one URL, the primary is
//! lost, the standby is promoted, and what a call keeps is what the standby had received before it was.
//!
//! Replication is asynchronous unless a scenario says so, and a write is "replicated" when the standby's received
//! position has passed the primary's position taken after it, which the harness waits for as a condition. Where a
//! write must not be replicated the standby is cut off first, and the primary lists no standby before the write.

use std::time::Duration;

use ostrel_e2e::cluster::{ClusterOptions, Deployment, Migration};
use ostrel_e2e::node_config::Timing;
use ostrel_e2e::postgres::{PostgresCluster, PostgresStack, Replication};
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::{Behaviour, invoice_number};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{CallState, CallStatus, GetCallRequest};
use ostrel_sdk::{Attachment, Executed, OutcomeCode};

use crate::postgres_backend::serving_contracts;
use crate::support::{LONG_CALL, Test, accepted, failed, invoice_of, issue_call, options};

const GROUP: &str = "warehouse";
const CALLER_NODE: usize = 0;
const RESPONDER_NODE: usize = 1;

/// Two nodes whose reapers and sweeps are out of reach, so that nothing but the scenario writes a call's state.
fn quiet_nodes() -> ClusterOptions {
    ClusterOptions {
        timing: Timing {
            reaper_interval: Duration::from_mins(10),
            sweep_interval: Duration::from_mins(10),
            ..Timing::default()
        },
        ..options(2)
    }
}

async fn on_a_primary_and_a_standby(
    replication: Replication,
) -> Result<PostgresCluster, Box<dyn std::error::Error>> {
    let stack = PostgresStack::start_with_standby(replication).await?;
    let section = stack.section();
    let cluster = PostgresCluster::start_on(&stack, section, quiet_nodes(), Migration::Run).await?;
    serving_contracts(&cluster).await?;
    Ok(cluster)
}

/// The call as `node` reads it, once a read of it was answered at all: a node whose connections the lost primary
/// broke answers `INTERNAL` to the reads that find them broken, and nothing of the call.
async fn read_when_answered(
    cluster: &Deployment,
    node: usize,
    call_id: CallId,
) -> Result<CallStatus, Box<dyn std::error::Error>> {
    let read = until("the node reading the call", GRACE * 3, || async {
        cluster
            .raw_client(node)
            .await
            .ok()?
            .get_call(GetCallRequest {
                call_id: call_id.to_string(),
                include_result: true,
                on_behalf_of: String::new(),
            })
            .await
            .ok()
    })
    .await?;
    Ok(read)
}

/// A call made after the failover is answered: the nodes, never restarted, reconnected through their URL.
async fn a_call_after_the_failover_is_answered(caller: &ostrel_sdk::Client, tag: &str) -> Test {
    let order = Behaviour::Answer.order_id(tag);
    let answered = until("a call after the failover answered", GRACE * 3, || {
        Box::pin(async {
            let call = issue_call(&order, LONG_CALL).ok()?;
            let completion = bounded("the call ending", GRACE, caller.call(call))
                .await
                .ok()?;
            invoice_of(completion).ok()
        })
    })
    .await?;
    assert_eq!(answered, invoice_number(&order));
    Ok(())
}

/// A call the caller is waiting on, held in its handler at a gate on the responder's node. A stream that waits
/// through the loss of the primary may end `INTERNAL` while the call survives, so a scenario that fails over
/// detaches the stream and attaches again by the call id.
struct HeldCall {
    responder: ostrel_e2e::responder_process::ResponderProcess,
    caller: ostrel_sdk::Client,
    handle: ostrel_sdk::CallHandle,
    order: String,
}

async fn a_call_held_in_its_handler(
    cluster: &Deployment,
    tag: &str,
) -> Result<HeldCall, Box<dyn std::error::Error>> {
    let responder = cluster.responder(RESPONDER_NODE, GROUP, 2)?;
    let caller = cluster.client(CALLER_NODE).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id(tag);
    let handle = accepted(&caller, issue_call(&order, LONG_CALL)?).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    Ok(HeldCall {
        responder,
        caller,
        handle,
        order,
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_whose_writes_the_standby_received_is_answered_after_the_promotion_without_a_restart()
-> Test {
    let cluster = on_a_primary_and_a_standby(Replication::Asynchronous).await?;
    let HeldCall {
        mut responder,
        caller,
        handle,
        order,
    } = a_call_held_in_its_handler(&cluster, "o-replicated").await?;
    let call_id = handle.call_id();
    handle.detach().await;
    cluster
        .stack
        .until_the_standby_has_the_writes_so_far(GRACE * 3)
        .await?;

    cluster.stack.lose_the_primary().await?;
    cluster.stack.promote_the_standby().await?;

    for node in 0..cluster.nodes.len() {
        let read = read_when_answered(&cluster, node, call_id).await?;
        assert_eq!(
            (read.state(), read.outcome),
            (CallState::Running, None),
            "node {node} reads the call the promoted standby holds"
        );
    }
    responder.release("held").await?;
    let completion = until("the call attached to and ended", GRACE * 3, || async {
        match caller.attach(call_id, None).await.ok()? {
            Attachment::Ended(completion) => Some(completion),
            Attachment::Running(attached) => {
                bounded("the attached call ending", GRACE, attached.result())
                    .await
                    .ok()
            }
        }
    })
    .await?;
    assert_eq!(invoice_of(completion)?, invoice_number(&order));
    responder.exactly(&format!("started {order}"), 1).await?;
    a_call_after_the_failover_is_answered(&caller, "o-after-the-promotion").await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_whose_result_the_standby_never_received_is_the_running_call_the_promoted_standby_holds()
-> Test {
    let cluster = on_a_primary_and_a_standby(Replication::Asynchronous).await?;
    let HeldCall {
        mut responder,
        caller,
        handle,
        order,
    } = a_call_held_in_its_handler(&cluster, "o-replicated-in-part").await?;
    let call_id = handle.call_id();
    cluster
        .stack
        .until_the_standby_has_the_writes_so_far(GRACE * 3)
        .await?;
    cluster.stack.cut_the_standby_off().await?;
    responder.release("held").await?;
    let told = bounded("the caller told the result", GRACE * 3, handle.result()).await?;
    let on_the_primary = read_when_answered(&cluster, CALLER_NODE, call_id).await?;

    cluster.stack.lose_the_primary().await?;
    cluster.stack.promote_the_standby().await?;

    assert_eq!(invoice_of(told)?, invoice_number(&order));
    assert_eq!(on_the_primary.state(), CallState::Completed);
    for node in 0..cluster.nodes.len() {
        let read = read_when_answered(&cluster, node, call_id).await?;
        assert_eq!(
            (read.state(), read.outcome, read.payload),
            (CallState::Running, None, Vec::new()),
            "node {node}: the promoted standby holds the call as it was when the link was cut"
        );
    }
    a_call_after_the_failover_is_answered(&caller, "o-after-the-partial-promotion").await
}

#[tokio::test(flavor = "multi_thread")]
async fn an_admission_unconfirmed_when_the_primary_was_lost_ends_internal_backend_ambiguous_and_is_not_on_the_standby_promoted_after()
-> Test {
    let cluster = on_a_primary_and_a_standby(Replication::Synchronous).await?;
    let responder = cluster.responder(RESPONDER_NODE, GROUP, 2)?;
    let caller = cluster.client(CALLER_NODE).await?;
    responder.until_ready(GRACE).await?;
    cluster.stack.cut_the_standby_off().await?;
    let order = Behaviour::Answer.order_id("o-in-flight");
    let schema = &cluster.section.schema;
    let calls_table = format!("{schema}.calls");
    let count_of_calls = format!("SELECT count(*) FROM {calls_table}");

    let calling = bounded(
        "the call ending",
        GRACE * 6,
        caller.call(issue_call(&order, LONG_CALL)?),
    );
    let failing_over = async {
        cluster
            .stack
            .until_a_write_to_a_relation_waits_for_the_standby(&calls_table, GRACE * 3)
            .await?;
        cluster.stack.lose_the_primary().await?;
        Ok::<(), Box<dyn std::error::Error>>(())
    };
    let (completion, failed_over) = tokio::join!(calling, failing_over);
    failed_over?;
    let failure = failed(completion?)?;
    cluster.stack.promote_the_standby().await?;

    assert_eq!(
        (
            failure.code(),
            failure.executed(),
            failure.detail_code().to_owned()
        ),
        (
            OutcomeCode::Internal,
            Executed::Unknown,
            "BACKEND_AMBIGUOUS".to_owned()
        )
    );
    let calls = cluster.stack.standby_sql(&count_of_calls).await?;
    assert_eq!(
        calls.trim(),
        "0",
        "the unconfirmed admission is not on the promoted standby"
    );
    a_call_after_the_failover_is_answered(&caller, "o-after-the-ambiguous-admission").await
}
