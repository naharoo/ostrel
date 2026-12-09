//! The herd of the queue wake, measured in process on Redis: one enqueue with idle registrations of one group
//! holding credits, each of which claims on the notification of the queue, as a Session wakes its registrations.

use std::num::NonZeroU64;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::StreamExt as _;
use ostrel_backend::Backend;
use ostrel_backend::types::{Channel, Event, QueueGroup, SessionId, SpanId, Target};
use ostrel_proto::identifiers::{GroupName, OpId};
use tokio::sync::mpsc;

use crate::costs::{backend_on, claim_of, parsed, queue_for, registration_of};
use crate::rig::BenchError;
use ostrel_bench::samples::{Row, summarize};

pub(crate) const REGISTRATIONS: [usize; 3] = [10, 100, 1_000];
const ENQUEUES: usize = 7;
const BOUND: Duration = Duration::from_secs(120);

enum Report {
    Subscribed,
    Claimed {
        at: Instant,
        took: Duration,
        got: usize,
    },
}

/// For each of `REGISTRATIONS`, `ENQUEUES` enqueues of one invocation for the group, each made after every
/// registration was idle again: the time from the enqueue until some claim took the invocation, the claim scripts
/// run (one per registration) and the time they took in all.
#[expect(
    clippy::too_many_lines,
    reason = "one measurement read top to bottom: watchers, enqueues, the claims they report"
)]
pub(crate) async fn queue_wake_herd(url: &str) -> Result<Vec<Row>, BenchError> {
    let mut rows = Vec::new();
    for registrations in REGISTRATIONS {
        let backend = backend_on(url, "herd").await?;
        let op: OpId = parsed("acme.orders.v1.Orders/Create")?;
        let group: GroupName = parsed("herd")?;
        let (report, mut reports) = mpsc::unbounded_channel();
        let mut watchers = Vec::new();
        for index in 0..registrations {
            let session = SessionId::try_from(format!("session-{index}"))?;
            let registration = registration_of(&group, &op, &session);
            let events = backend
                .subscribe(&[Channel::Queue {
                    op: op.clone(),
                    group: QueueGroup::Group(group.clone()),
                }])
                .await?;
            backend.register(registration.clone()).await?;
            let (backend, report) = (Arc::clone(&backend), report.clone());
            watchers.push(tokio::spawn(async move {
                let mut events = events;
                drop(report.send(Report::Subscribed));
                let mut round = 0_usize;
                while let Some(event) = events.next().await {
                    if !matches!(event, Event::Enqueued { .. }) {
                        continue;
                    }
                    let Ok(request) = claim_of(&registration, &format!("claim-{index}-{round}"))
                    else {
                        return;
                    };
                    round += 1;
                    let started = Instant::now();
                    let Ok(claimed) = backend.claim_invocations(request).await else {
                        return;
                    };
                    let at = Instant::now();
                    drop(report.send(Report::Claimed {
                        at,
                        took: at - started,
                        got: claimed.invocations.len(),
                    }));
                }
            }));
        }
        for _ in 0..registrations {
            match tokio::time::timeout(BOUND, reports.recv()).await {
                Ok(Some(Report::Subscribed)) => {}
                _other => return Err("a registration's watch did not open".into()),
            }
        }
        let mut until_claimed = Vec::new();
        let mut script_time = Vec::new();
        for _ in 0..ENQUEUES {
            let enqueued = Instant::now();
            queue_for(
                backend.as_ref(),
                &op,
                Target::Group {
                    branch: ostrel_proto::identifiers::Branch::Unicast,
                    group: group.clone(),
                    span_id: SpanId::from_nonzero(NonZeroU64::MIN),
                },
            )
            .await?;
            let mut first_taken: Option<Instant> = None;
            let mut taken = 0;
            let mut total = Duration::ZERO;
            for _ in 0..registrations {
                match tokio::time::timeout(BOUND, reports.recv()).await {
                    Ok(Some(Report::Claimed { at, took, got })) => {
                        total += took;
                        if got > 0 {
                            taken += got;
                            first_taken = Some(first_taken.map_or(at, |first| first.min(at)));
                        }
                    }
                    _other => return Err("a registration did not claim on the enqueue".into()),
                }
            }
            if taken != 1 {
                return Err(format!("the claims took {taken} invocations, not one").into());
            }
            until_claimed.push(first_taken.ok_or("no claim took the invocation")? - enqueued);
            script_time.push(total);
        }
        for watcher in &watchers {
            watcher.abort();
        }
        rows.push(summarize(
            &format!("queue wake, {registrations} registrations: enqueue until claimed"),
            &until_claimed,
            None,
        )?);
        rows.push(summarize(
            &format!(
                "queue wake, {registrations} registrations: all {registrations} claim scripts, summed"
            ),
            &script_time,
            None,
        )?);
    }
    Ok(rows)
}
