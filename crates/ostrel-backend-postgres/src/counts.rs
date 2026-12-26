use ostrel_backend::Result;
use ostrel_backend::types::{ClusterCounts, QueueGroup};
use ostrel_gateway_proto::identifiers::{GroupName, OpId};

use crate::backend::PostgresBackend;
use crate::call_record::UNASSIGNED_QUEUE;
use crate::functions::{column, parse_stored, unexpected, within};

impl PostgresBackend {
    pub(crate) async fn counts_of_cluster(&self) -> Result<ClusterCounts> {
        let function = "cluster_counts";
        let rows = self.read(function, &[]).await?;
        let mut counts = ClusterCounts::default();
        for row in &rows {
            let kind: String = column(row, 0)?;
            let op: OpId = parse_stored(&column::<String>(row, 1)?, function)?;
            match kind.as_str() {
                "calls" => {
                    counts
                        .calls_in_flight
                        .insert(op, within(column(row, 3)?, function)?);
                }
                "queues" => {
                    let group = column::<String>(row, 2)?;
                    let group = if group == UNASSIGNED_QUEUE {
                        QueueGroup::Unassigned
                    } else {
                        QueueGroup::Group(parse_stored(&group, function)?)
                    };
                    counts
                        .queue_depth
                        .insert((op, group), within(column(row, 3)?, function)?);
                }
                "registrations" => {
                    let group: GroupName = parse_stored(&column::<String>(row, 2)?, function)?;
                    let registrations: u64 = within(column(row, 3)?, function)?;
                    let credits: u64 = within(column(row, 4)?, function)?;
                    counts
                        .registrations
                        .insert((op.clone(), group.clone()), registrations);
                    counts.free_credits.insert((op, group), credits);
                }
                _ => return Err(unexpected(function, "a known kind of count")),
            }
        }
        Ok(counts)
    }
}
