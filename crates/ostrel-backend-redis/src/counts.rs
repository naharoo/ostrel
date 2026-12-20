use ostrel_backend::Result;
use ostrel_backend::types::{ClusterCounts, QueueGroup};
use ostrel_gateway_proto::identifiers::{GroupName, OpId};
use redis::Value;

use crate::reply::Fields;
use crate::scripts::ScriptName;

/// The unassigned queue's group in the Backend's keys.
const UNASSIGNED: &str = "*";

/// The counts of the cluster as the script replies them: the calls in flight by op, the queues' depths and the
/// live registrations with their credits.
pub(crate) fn cluster_counts(reply: Value) -> Result<ClusterCounts> {
    let mut reply = Fields::new(ScriptName::ClusterCounts, reply)?;
    let tag = reply.text()?;
    if tag != "counts" {
        return Err(reply.unknown_tag(&tag));
    }
    let mut counts = ClusterCounts::default();
    for mut row in reply.nested()?.rows()? {
        let op: OpId = row.parse()?;
        let calls = row.number()?;
        row.finish()?;
        counts.calls_in_flight.insert(op, calls);
    }
    for mut row in reply.nested()?.rows()? {
        let op: OpId = row.parse()?;
        let group = row.text()?;
        let depth = row.number()?;
        let queue = queue_group(&row, &group)?;
        row.finish()?;
        counts.queue_depth.insert((op, queue), depth);
    }
    for mut row in reply.nested()?.rows()? {
        let op: OpId = row.parse()?;
        let group: GroupName = row.parse()?;
        let registrations = row.number()?;
        let credits = row.number()?;
        row.finish()?;
        counts
            .registrations
            .insert((op.clone(), group.clone()), registrations);
        counts.free_credits.insert((op, group), credits);
    }
    reply.finish()?;
    Ok(counts)
}

fn queue_group(row: &Fields, group: &str) -> Result<QueueGroup> {
    if group == UNASSIGNED {
        return Ok(QueueGroup::Unassigned);
    }
    group
        .parse()
        .map(QueueGroup::Group)
        .map_err(|_unparsable| row.unexpected_word("a group name", group))
}

#[cfg(test)]
#[path = "counts_test.rs"]
mod counts_test;
