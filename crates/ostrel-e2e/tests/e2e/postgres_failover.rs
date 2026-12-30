//! A failover of the Postgres primary, end to end: the nodes list a primary and a standby in one URL, the primary is
//! lost, the standby is promoted, and what a call keeps is what the standby had received before it was.
//!
//! Replication is asynchronous unless a scenario says so, and a write is "replicated" when the standby's received
//! position has passed the primary's position taken after it, which the harness waits for as a condition. Where a
//! write must not be replicated the standby is cut off first, and the primary lists no standby before the write.

use std::time::Duration;

use std::error::Error;
use std::future::Future;

use ostrel_contract_fixtures::billing_contract::{Invoices, pb as billing};
use ostrel_core::admission::admit_retry::{ADMIT_TRIES, BACKOFF_CAP};
use ostrel_core::armed_waits::ADMISSION_BACKOFF_LABEL;
use ostrel_e2e::cluster::{ClusterOptions, Deployment, Migration};
use ostrel_e2e::node_config::Timing;
use ostrel_e2e::postgres::{PostgresCluster, PostgresStack, Replication};
use ostrel_e2e::raw_client::{RawError, call_header};
use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_e2e::warehouse::{Behaviour, invoice_number};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    CallState, CallStatus, GetCallRequest, invoke_server_frame,
};
use ostrel_sdk::{Attachment, Completion, OutcomeCode};
use prost::Message as _;
use tokio::sync::Notify;
use tonic::Code;

use crate::admission::header_frame;
use crate::postgres_backend::serving_contracts;
use crate::support::{
    LONG_CALL, Test, accepted, invoice_of, issue_call, on_a_manual_clock, options,
    with_tokens_out_of_reach_of_the_clock,
};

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
) -> Result<PostgresCluster, Box<dyn Error>> {
    let stack = PostgresStack::start_with_standby(replication).await?;
    started_on(&stack, quiet_nodes()).await
}

/// Nodes with one command connection each, so that the connection the failover left dead is the one a node's
/// first command finds and that command alone is refused.
async fn started_on(
    stack: &std::sync::Arc<PostgresStack>,
    nodes: ClusterOptions,
) -> Result<PostgresCluster, Box<dyn Error>> {
    let section = ostrel_e2e::node_config::PostgresSection {
        pool_size: Some(1),
        ..stack.section()
    };
    let cluster = PostgresCluster::start_on(stack, section, nodes, Migration::Run).await?;
    serving_contracts(&cluster).await?;
    Ok(cluster)
}

/// What the first answer of a probe is, once no more than one probe was refused: a node whose one command
/// connection the failover left dead refuses the first command that uses it and none after. A second refusal, or
/// no answer within the failure bound, fails with every refusal seen.
async fn after_at_most_one_refusal<T, Probe, Probing>(
    what: &str,
    mut probe: Probe,
) -> Result<T, Box<dyn Error>>
where
    Probe: FnMut() -> Probing,
    Probing: Future<Output = Result<T, String>>,
{
    let mut refusals = Vec::new();
    let looking = async {
        loop {
            match probe().await {
                Ok(answer) => return Ok(answer),
                Err(refusal) => refusals.push(refusal),
            }
            if refusals.len() > 1 {
                return Err(format!("{what} was refused more than once"));
            }
        }
    };
    let ended = tokio::time::timeout(GRACE * 3, looking).await;
    match ended {
        Ok(Ok(answer)) => Ok(answer),
        Ok(Err(refused)) => Err(format!("{refused}: {refusals:?}").into()),
        Err(_elapsed) => Err(format!("{what} had no answer within the bound: {refusals:?}").into()),
    }
}

/// How `node` answers a read of the call: the status it holds, or the status that refuses the read as unknown.
/// `INTERNAL` is the refusal of a dead connection and answers nothing of the call.
async fn read_after_the_failover(
    cluster: &Deployment,
    node: usize,
    call_id: CallId,
) -> Result<Result<CallStatus, tonic::Status>, Box<dyn Error>> {
    after_at_most_one_refusal("a read of the call", || async {
        let raw = cluster
            .raw_client(node)
            .await
            .map_err(|error| format!("node {node} could not be reached: {error}"))?;
        let read = raw
            .get_call(GetCallRequest {
                call_id: call_id.to_string(),
                include_result: true,
                on_behalf_of: String::new(),
            })
            .await;
        match read {
            Ok(status) => Ok(Ok(status)),
            Err(RawError::Status(status)) if status.code() != Code::Internal => Ok(Err(status)),
            Err(other) => Err(format!("node {node} answered the read as {other:?}")),
        }
    })
    .await
}

/// The call as `node` holds it.
async fn held_by_the_node(
    cluster: &Deployment,
    node: usize,
    call_id: CallId,
) -> Result<CallStatus, Box<dyn Error>> {
    read_after_the_failover(cluster, node, call_id)
        .await?
        .map_err(|status| format!("node {node} does not know the call: {status:?}").into())
}

/// The one call made after the failover is answered: the nodes, never restarted, reconnected through their URL.
async fn a_call_after_the_failover_is_answered(caller: &ostrel_sdk::Client, tag: &str) -> Test {
    let order = Behaviour::Answer.order_id(tag);
    let completion = bounded(
        "the call after the failover ending",
        GRACE * 3,
        caller.call(issue_call(&order, LONG_CALL)?),
    )
    .await?;
    assert_eq!(invoice_of(completion)?, invoice_number(&order));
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
) -> Result<HeldCall, Box<dyn Error>> {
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
        let read = held_by_the_node(&cluster, node, call_id).await?;
        assert_eq!(
            (read.state(), read.outcome),
            (CallState::Running, None),
            "node {node} reads the call the promoted standby holds"
        );
    }
    let attached = match bounded("the attachment", GRACE, caller.attach(call_id, None)).await? {
        Ok(attached) => attached,
        Err(failure) => return Err(format!("the attachment was refused: {failure:?}").into()),
    };
    responder.release("held").await?;
    let completion = match attached {
        Attachment::Ended(completion) => completion,
        Attachment::Running(running) => {
            bounded("the attached call ending", GRACE * 3, running.result()).await?
        }
    };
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
    let on_the_primary = held_by_the_node(&cluster, CALLER_NODE, call_id).await?;

    cluster.stack.lose_the_primary().await?;
    cluster.stack.promote_the_standby().await?;

    assert_eq!(invoice_of(told)?, invoice_number(&order));
    assert_eq!(on_the_primary.state(), CallState::Completed);
    for node in 0..cluster.nodes.len() {
        let read = held_by_the_node(&cluster, node, call_id).await?;
        assert_eq!(
            (read.state(), read.outcome, read.payload),
            (CallState::Running, None, Vec::new()),
            "node {node}: the promoted standby holds the call as it was when the link was cut"
        );
    }
    a_call_after_the_failover_is_answered(&caller, "o-after-the-partial-promotion").await
}

/// The final frame of a call made over a raw stream, whose outcome carries the id the caller attaches by.
async fn ended_outcome_of(
    cluster: &Deployment,
    order: &str,
    within: Duration,
) -> Result<ostrel_gateway_proto::ostrel::gateway::v1::Outcome, Box<dyn Error>> {
    let raw = cluster.raw_client(CALLER_NODE).await?;
    let mut call = raw.invoke();
    let request = billing::IssueRequest {
        order_id: order.to_owned(),
    };
    call.send(header_frame(call_header(
        Invoices::ISSUE,
        request.encode_to_vec(),
    )))
    .await?;
    let frames = call
        .collect_until(within, |frame| {
            matches!(frame.frame, Some(invoke_server_frame::Frame::Final(_)))
        })
        .await?;
    frames
        .into_iter()
        .filter_map(|frame| frame.frame)
        .find_map(|frame| match frame {
            invoke_server_frame::Frame::Final(done) => done.outcome,
            invoke_server_frame::Frame::Accepted(_)
            | invoke_server_frame::Frame::Item(_)
            | invoke_server_frame::Frame::Credits(_)
            | invoke_server_frame::Frame::Progress(_)
            | invoke_server_frame::Frame::Branch(_)
            | invoke_server_frame::Frame::Moved(_)
            | invoke_server_frame::Frame::Keepalive(_) => None,
        })
        .ok_or_else(|| "the call ended with no final frame".into())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_admission_unconfirmed_when_the_primary_was_lost_ends_internal_backend_ambiguous_and_its_id_is_unknown_to_the_standby_promoted_after()
-> Test {
    let cluster = on_a_primary_and_a_standby(Replication::Synchronous).await?;
    let responder = cluster.responder(RESPONDER_NODE, GROUP, 2)?;
    let caller = cluster.client(CALLER_NODE).await?;
    responder.until_ready(GRACE).await?;
    cluster.stack.cut_the_standby_off().await?;
    let order = Behaviour::Answer.order_id("o-in-flight");
    let calls_table = format!("{}.calls", cluster.section.schema);

    let calling = ended_outcome_of(&cluster, &order, GRACE * 6);
    let failing_over = async {
        cluster
            .stack
            .until_a_write_to_a_relation_waits_for_the_standby(&calls_table, GRACE * 3)
            .await?;
        cluster.stack.lose_the_primary().await?;
        Ok::<(), Box<dyn Error>>(())
    };
    let (outcome, failed_over) = tokio::join!(calling, failing_over);
    failed_over?;
    let outcome = outcome?;
    cluster.stack.promote_the_standby().await?;

    assert_eq!(
        (
            outcome.code(),
            outcome.executed(),
            outcome.detail_code.as_str()
        ),
        (
            ostrel_gateway_proto::ostrel::gateway::v1::OutcomeCode::Internal,
            ostrel_gateway_proto::ostrel::gateway::v1::Executed::Unknown,
            "BACKEND_AMBIGUOUS"
        )
    );
    let call_id: CallId = outcome.call_id.parse()?;
    for node in 0..cluster.nodes.len() {
        let read = read_after_the_failover(&cluster, node, call_id).await?;
        let Err(status) = read else {
            return Err(format!("node {node} reads the vanished call: {read:?}").into());
        };
        assert_eq!(status.code(), Code::NotFound, "node {node}: {status:?}");

        let client = cluster.client(node).await?;
        let attached = after_at_most_one_refusal("an attach to the call", || async {
            match client.attach(call_id, None).await {
                Ok(Attachment::Ended(Completion::Failed(failure)))
                    if failure.code() != OutcomeCode::Internal =>
                {
                    Ok(failure)
                }
                other => Err(format!("node {node} answered the attach as {other:?}")),
            }
        })
        .await?;
        assert_eq!(
            (attached.code(), attached.reject_reason()),
            (OutcomeCode::Rejected, ostrel_sdk::RejectReason::NotFound),
            "node {node}"
        );
    }
    a_call_after_the_failover_is_answered(&caller, "o-after-the-ambiguous-admission").await
}

/// The ordering the real-clock scenario cannot make: the admission the loss caught is held asleep on its backoff, on
/// a clock that moves only when a move is waited for, the standby is promoted, and only then the clock moves, once
/// for each time the admission is observed asleep again, at most as often as it has tries after the first. The
/// call is answered by the node whose retry reached the promoted standby; that the retry carries the call's id is
/// pinned by the unit tests of the admission retry, not here.
#[tokio::test(flavor = "multi_thread")]
async fn an_admission_the_loss_caught_is_retried_on_the_promoted_standby_and_admitted_once_when_the_promotion_comes_before_the_clock_moves()
-> Test {
    let stack = PostgresStack::start_with_standby(Replication::Synchronous).await?;
    let cluster = started_on(
        &stack,
        with_tokens_out_of_reach_of_the_clock(on_a_manual_clock(2)),
    )
    .await?;
    let responder = cluster.responder_on_the_manual_clock(RESPONDER_NODE, GROUP, 2)?;
    let caller = cluster.client_on_the_manual_clock(CALLER_NODE).await?;
    responder.until_ready(GRACE).await?;
    cluster.stack.cut_the_standby_off().await?;
    let order = Behaviour::Answer.order_id("o-retried-after-promotion");
    let calls_table = format!("{}.calls", cluster.section.schema);

    let calling = bounded(
        "the call ending",
        GRACE * 6,
        caller.call(issue_call(&order, LONG_CALL)?),
    );
    let ended = Notify::new();
    let failing_over_then_moving_the_clock = async {
        cluster
            .stack
            .until_a_write_to_a_relation_waits_for_the_standby(&calls_table, GRACE * 3)
            .await?;
        cluster.stack.lose_the_primary().await?;
        cluster.stack.promote_the_standby().await?;
        let mut asleep_at = 0;
        for _ in 1..ADMIT_TRIES.get() {
            tokio::select! {
                woken = cluster.until_asleep_after(CALLER_NODE, ADMISSION_BACKOFF_LABEL, asleep_at) => {
                    asleep_at = woken?;
                    cluster.advance_clock(BACKOFF_CAP).await?;
                }
                () = ended.notified() => break,
            }
        }
        Ok::<(), Box<dyn Error>>(())
    };
    let calling = async {
        let completion = calling.await;
        ended.notify_one();
        completion
    };
    let (completion, moved) = tokio::join!(calling, failing_over_then_moving_the_clock);
    moved?;

    assert_eq!(invoice_of(completion?)?, invoice_number(&order));
    let held = cluster
        .stack
        .standby_sql(&format!("SELECT count(*) FROM {calls_table}"))
        .await?;
    assert_eq!(held.trim(), "1", "the call is on the promoted standby once");
    responder.exactly(&format!("started {order}"), 1).await?;
    Ok(())
}
