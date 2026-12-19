use std::time::Duration;

use ostrel_backend::Result;
use ostrel_backend::types::{ExpiryKind, ExpirySubject, NodeCounts, NodeInfo};
use ostrel_gateway_proto::identifiers::NodeId;
use redis::Value;

use crate::expiry::expiry_id;
use crate::reply::Fields;
use crate::scripts::{ScriptArgs, ScriptName};
use crate::ttl::Ttl;

/// A node's heartbeat: its record and the lease that keeps it listed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Heartbeat<'node> {
    node: &'node NodeInfo,
    ttl: Ttl,
}

impl<'node> Heartbeat<'node> {
    pub(crate) fn new(node: &'node NodeInfo, ttl: Duration) -> Result<Self> {
        Ok(Self {
            node,
            ttl: crate::ttl::ttl(ttl)?,
        })
    }

    pub(crate) fn args(&self) -> ScriptArgs {
        ScriptArgs::new()
            .text(self.node.node_id)
            .text(&self.node.version)
            .text(self.node.started_at)
            .text(self.ttl.micros())
            .text(ExpiryKind::NodeLease.name())
            .text(node_lease_id(self.node.node_id))
            .text(
                self.node
                    .counts
                    .map_or(String::new(), |counts| counts.connections.to_string()),
            )
            .text(
                self.node
                    .counts
                    .map_or(String::new(), |counts| counts.sessions.to_string()),
            )
            .text(self.node.counts.map_or(String::new(), |counts| {
                u8::from(counts.draining).to_string()
            }))
    }

    pub(crate) fn outcome(&self, reply: Value) -> Result<()> {
        let mut reply = Fields::new(ScriptName::NodeHeartbeat, reply)?;
        let tag = reply.text()?;
        match tag.as_str() {
            "ok" => reply.finish(),
            "beyond_time_range" => Err(crate::ttl::beyond_range(self.ttl, &mut reply)),
            _ => Err(reply.unknown_tag(&tag)),
        }
    }
}

pub(crate) fn node_leave_args(node_id: NodeId) -> ScriptArgs {
    ScriptArgs::new()
        .text(node_id)
        .text(ExpiryKind::NodeLease.name())
        .text(node_lease_id(node_id))
}

fn node_lease_id(node_id: NodeId) -> String {
    expiry_id(&ExpirySubject::Node(node_id)).to_string()
}

/// Reads the connections, the Sessions and whether it drains that a node published, all empty for a node that
/// published none.
fn counts(row: &mut Fields) -> Result<Option<NodeCounts>> {
    let connections = row.text()?;
    let sessions = row.text()?;
    let draining = row.text()?;
    if connections.is_empty() && sessions.is_empty() {
        return Ok(None);
    }
    let read = |count: &str, row: &Fields| {
        count
            .parse::<u64>()
            .ok()
            .ok_or_else(|| row.unexpected("a count of connections or Sessions", &Value::Nil))
    };
    let draining = match draining.as_str() {
        "0" => false,
        "1" => true,
        other => return Err(row.unexpected_word("a draining flag of 0 or 1", other)),
    };
    Ok(Some(NodeCounts {
        connections: read(&connections, row)?,
        sessions: read(&sessions, row)?,
        draining,
    }))
}

/// The live nodes, by node id.
pub(crate) fn live_nodes(reply: Value) -> Result<Vec<NodeInfo>> {
    let mut nodes = Fields::new(ScriptName::Nodes, reply)?
        .rows()?
        .into_iter()
        .map(|mut row| {
            let node = NodeInfo {
                node_id: row.parse()?,
                version: row.text()?,
                started_at: row.ts()?,
                lease_ends_at: Some(row.ts()?),
                counts: counts(&mut row)?,
            };
            row.finish()?;
            Ok(node)
        })
        .collect::<Result<Vec<_>>>()?;
    nodes.sort_by_key(|node| node.node_id);
    Ok(nodes)
}

#[cfg(test)]
#[path = "nodes_test.rs"]
mod nodes_test;
