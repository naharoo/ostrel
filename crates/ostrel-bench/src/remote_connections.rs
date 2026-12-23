//! The connections benchmark of the remote rig: the connections it holds itself, the same number on each node, and
//! what each node's `/metrics` says it holds, reported side by side. A node that counts otherwise is reported,
//! never hidden, and the figure is told with the disagreement beside it.

use ostrel_bench::connection_check::{
    count_when_settled, cross_check, open_connections, tallies_of,
};
use ostrel_bench::connections::{
    BATCH, HELD_CALL_TIMEOUT, TOKEN_LIFE, batches, responder_capacities, tally, token_refresh_due,
};
use ostrel_contract_fixtures::billing_contract::Invoices;
use ostrel_e2e::responder_process::ResponderProcess;
use ostrel_gateway_proto::ostrel::gateway::v1::CallHeader;

use crate::held_connections::{HELD_GATE, Holder, Token, open_batch, results};
use crate::remote_rig::RemoteRig;
use crate::rig::{BenchError, Rig as _};

/// The connections the data listener of `node` counts now.
async fn counted_on(rig: &RemoteRig, node: usize) -> Result<u64, BenchError> {
    let text = rig.metrics_of_node(node).await?;
    let listener = rig.data_listener();
    open_connections(&text, listener).ok_or_else(|| {
        format!(
            "the /metrics of node {node} has no ostrel_connections for the listener `{listener}`: name it with `--data-listener`"
        )
        .into()
    })
}

/// How often a node's gauge is read while it has not yet reached what is expected of it, and how far apart.
const SETTLE_READS: usize = 30;
const SETTLE_PACE: std::time::Duration = std::time::Duration::from_secs(1);

/// The connections `node` counts once its gauge has reached `expected`, or the last it read after
/// [`SETTLE_READS`] reads.
async fn counted_when_settled(
    rig: &RemoteRig,
    node: usize,
    expected: u64,
) -> Result<u64, BenchError> {
    count_when_settled(SETTLE_READS, SETTLE_PACE, expected, async || {
        counted_on(rig, node).await
    })
    .await
}

/// `per_node` connections on each node of `rig`, one held call on each, and the lines that tell what was held and
/// what each node counted. The Responders that serve the calls together give a credit to every one.
pub(crate) async fn connections(
    rig: &RemoteRig,
    rig_responder: &mut ResponderProcess,
    per_node: usize,
) -> Result<Vec<String>, BenchError> {
    let nodes = rig.node_count();
    let mut responders = Vec::new();
    for capacity in responder_capacities(per_node.saturating_mul(nodes)) {
        responders.push(rig.responder("bench", capacity).await?);
    }
    let template = CallHeader {
        op: Invoices::ISSUE.to_owned(),
        timeout: Some(HELD_CALL_TIMEOUT.try_into()?),
        ..CallHeader::default()
    };
    let mut before = Vec::with_capacity(nodes);
    for node in 0..nodes {
        before.push(counted_on(rig, node).await?);
    }
    let mut holders: Vec<Holder> = Vec::new();
    let mut held_on = Vec::with_capacity(nodes);
    let mut refusals = Vec::new();
    for node in 0..nodes {
        let (endpoint, value) = rig.endpoint_and_token_of(node).await?;
        let mut token = Token::of(endpoint.clone(), value);
        let mut opened_here = 0_u64;
        'node: for batch in batches(per_node, BATCH) {
            if token_refresh_due(token.fetched.elapsed(), TOKEN_LIFE) {
                let (_endpoint, value) = rig.endpoint_and_token_of(node).await?;
                token = Token::of(endpoint.clone(), value);
            }
            for opened in open_batch(&token, batch, &template).await? {
                match opened {
                    Ok(holder) => {
                        holders.push(holder);
                        opened_here += 1;
                    }
                    Err(refused) => {
                        refusals.push(format!(
                            "connections: node {node} refused after {opened_here} of {per_node}: {}",
                            refused.text
                        ));
                        break 'node;
                    }
                }
            }
        }
        held_on.push(opened_here);
    }
    let mut after = Vec::with_capacity(nodes);
    for node in 0..nodes {
        let expected =
            before.get(node).copied().unwrap_or(0) + held_on.get(node).copied().unwrap_or(0);
        after.push(counted_when_settled(rig, node, expected).await?);
    }
    let names = rig.ops_urls();
    let report = cross_check(&tallies_of(&names, &held_on, &before, &after));

    let opened = holders.len();
    rig_responder.release(HELD_GATE).await?;
    for responder in &mut responders {
        responder.release(HELD_GATE).await?;
    }
    let told = tally(&results(holders).await?);
    let mut lines = vec![format!(
        "connections over {nodes} nodes, {per_node} asked of each: opened {opened} (the number the nodes are cross-checked on), then held to the end {}, lost {}, unconfirmed {}",
        told.held,
        told.lost.iter().map(|lost| lost.count).sum::<usize>(),
        told.unconfirmed
    )];
    for lost in &told.lost {
        lines.push(format!(
            "connections lost: {} x {}",
            lost.count, lost.reason
        ));
    }
    lines.extend(refusals);
    for node in 0..nodes {
        let baseline = before.get(node).copied().unwrap_or(0);
        let counted = counted_when_settled(rig, node, baseline).await?;
        if counted != baseline {
            lines.push(format!(
                "connections: node {node} still counts {counted} connections after the harness closed its own, {baseline} before it opened them"
            ));
        }
    }
    lines.extend(report.lines);
    Ok(lines)
}
