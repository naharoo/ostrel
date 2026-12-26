use std::time::Duration;

use ostrel_backend::Result;
use ostrel_backend::types::{NodeCounts, NodeInfo};
use ostrel_values::NodeId;
use postgres_types::Type;
use tokio_postgres::Row;

use crate::backend::PostgresBackend;
use crate::functions::{column, only_row, parse_stored, unexpected, within};
use crate::ttl::{beyond_range, instant, ttl_micros};

fn count(value: u64, function: &'static str) -> Result<i64> {
    i64::try_from(value).map_err(|_beyond| unexpected(function, "a count a bigint holds"))
}

impl PostgresBackend {
    pub(crate) async fn record_heartbeat(&self, node: &NodeInfo, ttl: Duration) -> Result<()> {
        let micros = ttl_micros(ttl, "node_heartbeat")?;
        let counts = node.counts;
        let connections = counts
            .map(|counts| count(counts.connections, "node_heartbeat"))
            .transpose()?;
        let sessions = counts
            .map(|counts| count(counts.sessions, "node_heartbeat"))
            .transpose()?;
        let draining = counts.map(|counts| counts.draining);
        let rows = self
            .mutate(
                "node_heartbeat",
                &[
                    (&node.node_id.to_string(), Type::TEXT),
                    (&node.version, Type::TEXT),
                    (&node.started_at.unix_micros(), Type::INT8),
                    (&micros, Type::INT8),
                    (&connections, Type::INT8),
                    (&sessions, Type::INT8),
                    (&draining, Type::BOOL),
                ],
            )
            .await?;
        let row = only_row(&rows, "node_heartbeat")?;
        match column::<String>(row, 0)?.as_str() {
            "ok" => Ok(()),
            "beyond_time_range" => Err(beyond_range(column(row, 1)?, ttl)?),
            _ => Err(unexpected("node_heartbeat", "a known outcome")),
        }
    }

    pub(crate) async fn remove_node(&self, node_id: &NodeId) -> Result<()> {
        self.mutate("node_leave", &[(&node_id.to_string(), Type::TEXT)])
            .await
            .map(drop)
    }

    pub(crate) async fn live_nodes(&self) -> Result<Vec<NodeInfo>> {
        let rows = self.read("live_nodes", &[]).await?;
        rows.iter().map(node_info).collect()
    }

    pub(crate) async fn sweep_nodes(&self, batch: u32) -> Result<u64> {
        let rows = self
            .mutate("sweep_nodes", &[(&i64::from(batch), Type::INT8)])
            .await?;
        within(column(only_row(&rows, "sweep_nodes")?, 0)?, "sweep_nodes")
    }
}

/// Reads `node id, version, started_at, lease end, connections, sessions, draining`; the counts are all null for
/// a node that published none.
fn node_info(row: &Row) -> Result<NodeInfo> {
    let function = "live_nodes";
    let connections: Option<i64> = column(row, 4)?;
    let sessions: Option<i64> = column(row, 5)?;
    let draining: Option<bool> = column(row, 6)?;
    let counts = match (connections, sessions, draining) {
        (Some(connections), Some(sessions), Some(draining)) => Some(NodeCounts {
            connections: within(connections, function)?,
            sessions: within(sessions, function)?,
            draining,
        }),
        (None, None, None) => None,
        _ => {
            return Err(unexpected(
                function,
                "counts that are all present or all absent",
            ));
        }
    };
    Ok(NodeInfo {
        node_id: parse_stored(&column::<String>(row, 0)?, function)?,
        version: column(row, 1)?,
        started_at: instant(column(row, 2)?)?,
        lease_ends_at: Some(instant(column(row, 3)?)?),
        counts,
    })
}
