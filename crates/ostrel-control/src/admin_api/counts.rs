//! `GET /counts`: the cluster's counts now, by op and group, and the instant they were read. Current values only:
//! no history is kept or answered, since a trend is Prometheus's.

use std::collections::BTreeMap;

use axum::Json;
use axum::http::Uri;
use axum::response::{IntoResponse, Response};
use ostrel_core::live_counts::{LiveCounts, QueueGroup};
use serde::Serialize;

use super::AdminApiState;
use super::query::Query;
use super::response;

/// The group an invocation that no group holds yet is counted under, as the metrics name it.
const UNASSIGNED: &str = "*";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CountsBody {
    sampled_at_unix_us: i64,
    totals: TotalsBody,
    calls_in_flight: Vec<OpCount>,
    queue_depth: Vec<GroupCount>,
    registrations: Vec<GroupCount>,
    free_credits: Vec<GroupCount>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TotalsBody {
    calls_in_flight: u64,
    queue_depth: u64,
    registrations: u64,
    free_credits: u64,
}

#[derive(Serialize)]
struct OpCount {
    op: String,
    count: u64,
}

#[derive(Serialize)]
struct GroupCount {
    op: String,
    group: String,
    count: u64,
}

fn by_group<K: Ord>(
    counts: &BTreeMap<K, u64>,
    name: impl Fn(&K) -> (String, String),
) -> Vec<GroupCount> {
    let mut listed: Vec<GroupCount> = counts
        .iter()
        .map(|(key, count)| {
            let (op, group) = name(key);
            GroupCount {
                op,
                group,
                count: *count,
            }
        })
        .collect();
    listed.sort_by(|a, b| (&a.op, &a.group).cmp(&(&b.op, &b.group)));
    listed
}

impl From<&LiveCounts> for CountsBody {
    fn from(live: &LiveCounts) -> Self {
        let counts = &live.counts;
        Self {
            sampled_at_unix_us: live.sampled_at.unix_micros(),
            totals: TotalsBody {
                calls_in_flight: counts.calls_in_flight.values().sum(),
                queue_depth: counts.queue_depth.values().sum(),
                registrations: counts.registrations.values().sum(),
                free_credits: counts.free_credits.values().sum(),
            },
            calls_in_flight: counts
                .calls_in_flight
                .iter()
                .map(|(op, count)| OpCount {
                    op: op.to_string(),
                    count: *count,
                })
                .collect(),
            queue_depth: by_group(&counts.queue_depth, |(op, group)| {
                let group = match group {
                    QueueGroup::Group(group) => group.to_string(),
                    QueueGroup::Unassigned => UNASSIGNED.to_owned(),
                };
                (op.to_string(), group)
            }),
            registrations: by_group(&counts.registrations, |(op, group)| {
                (op.to_string(), group.to_string())
            }),
            free_credits: by_group(&counts.free_credits, |(op, group)| {
                (op.to_string(), group.to_string())
            }),
        }
    }
}

pub(super) async fn counts(state: &AdminApiState, uri: &Uri) -> Response {
    if let Err(error) = Query::parse(uri, &[]) {
        return response::query_problem(&error).into_response();
    }
    match state.reads.counts.read(()).await {
        Ok(live) => Json(CountsBody::from(&live)).into_response(),
        Err(error) => response::read_problem(&error).into_response(),
    }
}
