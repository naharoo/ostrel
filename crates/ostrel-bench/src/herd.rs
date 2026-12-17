//! The queue wake, measured in process on Redis: one enqueue with idle registrations of one group holding credits,
//! woken by the node's own `QueueWakes` as a node wakes the registrations of its Sessions. A registration claims
//! when its feed wakes it and tells the wake how the claim ended, as a Session does.

use std::io::Write as _;
use std::num::NonZeroU64;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::StreamExt as _;
use ostrel_backend::types::{Channel, QueueGroup, SessionId, SpanId, Target};
use ostrel_backend::{Backend, SystemClock};
use ostrel_core::responders::{ClaimOutcome, QueueWakes};
use ostrel_proto::identifiers::{GroupName, OpId};
use tokio::sync::mpsc;

use crate::costs::{backend_on, claim_of, parsed, queue_for, registration_of};
use crate::rig::BenchError;
use ostrel_bench::samples::{Row, summarize};
use ostrel_bench::wake_round::WakeRound;

pub(crate) const REGISTRATIONS: [usize; 3] = [10, 100, 1_000];
/// Invocations queued ahead that no registration of the group may take, which every claim passes over, and the
/// numbers of registrations measured behind them.
pub(crate) const BACKLOG: usize = 1_000;
const REGISTRATIONS_BEHIND_A_BACKLOG: [usize; 2] = [10, 100];
const ENQUEUES: usize = 7;
const BOUND: Duration = Duration::from_secs(120);

struct Claimed {
    at: Instant,
    took: Duration,
    got: usize,
}

/// For each of `REGISTRATIONS`, `ENQUEUES` enqueues of one invocation for the group, each made after the wake of
/// the one before had gone as far as it goes: the time from the enqueue until some claim took the invocation, the
/// claim scripts the wake ran for it and the time they took in all.
#[expect(
    clippy::too_many_lines,
    reason = "one measurement read top to bottom: registrations, enqueues, the claims they report"
)]
pub(crate) async fn queue_wake_herd(url: &str) -> Result<Vec<Row>, BenchError> {
    let mut rows = Vec::new();
    let runs = REGISTRATIONS
        .into_iter()
        .map(|registrations| (registrations, 0))
        .chain(
            REGISTRATIONS_BEHIND_A_BACKLOG
                .into_iter()
                .map(|registrations| (registrations, BACKLOG)),
        );
    for (registrations, backlog) in runs {
        let behind = if backlog == 0 {
            String::new()
        } else {
            format!(" behind {backlog} passed-over invocations")
        };
        let backend = backend_on(url, "herd").await?;
        let op: OpId = parsed("acme.orders.v1.Orders/Create")?;
        let group: GroupName = parsed("herd")?;
        let elsewhere: GroupName = parsed("elsewhere")?;
        let mut queuing = tokio::task::JoinSet::new();
        for _ in 0..backlog {
            let (backend, op, elsewhere) = (Arc::clone(&backend), op.clone(), elsewhere.clone());
            queuing.spawn(async move {
                queue_for(
                    backend.as_ref(),
                    &op,
                    Target::Unassigned {
                        span_id: SpanId::from_nonzero(NonZeroU64::MIN),
                        allowed_groups: Some(vec![elsewhere]),
                    },
                )
                .await
                .map_err(|error| error.to_string())
            });
            if queuing.len() >= crate::costs::SETUP_CONCURRENCY {
                crate::costs::finish_one(&mut queuing).await?;
            }
        }
        while !queuing.is_empty() {
            crate::costs::finish_one(&mut queuing).await?;
        }
        let wakes = Arc::new(QueueWakes::new(Arc::new(SystemClock)));
        let serving = tokio::spawn({
            let (wakes, backend) = (Arc::clone(&wakes), Arc::clone(&backend));
            async move { wakes.serve(backend.as_ref()).await }
        });
        let (report, mut reports) = mpsc::unbounded_channel();
        let mut watchers = Vec::new();
        for index in 0..registrations {
            let session = SessionId::try_from(format!("session-{index}"))?;
            let registration = registration_of(&group, &op, &session);
            backend.register(registration.clone()).await?;
            let enrollment = wakes.enroll(registration.reg_id, &group, std::slice::from_ref(&op));
            enrollment.credited(true);
            let channels = [Channel::Queue {
                op: op.clone(),
                group: QueueGroup::Group(group.clone()),
            }];
            let feed = wakes
                .open_feed(backend.as_ref(), enrollment.feed_ticket(), &channels)
                .await?;
            let (backend, report, op) = (Arc::clone(&backend), report.clone(), op.clone());
            watchers.push(tokio::spawn(async move {
                let mut feed = feed;
                let mut round = 0_usize;
                while feed.next().await.is_some() {
                    let Ok(request) = claim_of(&registration, &format!("claim-{index}-{round}"))
                    else {
                        return;
                    };
                    round += 1;
                    enrollment.claim_began();
                    let started = Instant::now();
                    let Ok(claimed) = backend.claim_invocations(request).await else {
                        enrollment.claim_ended(ClaimOutcome::Failed);
                        return;
                    };
                    let at = Instant::now();
                    let got = claimed.invocations.len();
                    enrollment.claim_ended(if got > 0 {
                        ClaimOutcome::Took(vec![op.clone()])
                    } else if claimed.continuation.is_some() {
                        ClaimOutcome::Unfinished
                    } else if claimed.passed_over {
                        ClaimOutcome::PassedOver
                    } else {
                        ClaimOutcome::TookNothing
                    });
                    drop(report.send(Claimed {
                        at,
                        took: at - started,
                        got,
                    }));
                }
            }));
        }
        let mut until_claimed = Vec::new();
        let mut script_time = Vec::new();
        let mut claims = Vec::new();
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
            let mut round = WakeRound::new();
            while !round.is_settled() {
                match tokio::time::timeout(BOUND, reports.recv()).await {
                    Ok(Some(Claimed { at, took, got })) => round.record(at, took, got),
                    _other => return Err("the wake did not settle after the enqueue".into()),
                }
            }
            if round.taken() != 1 {
                return Err(
                    format!("the claims took {} invocations, not one", round.taken()).into(),
                );
            }
            until_claimed
                .push(round.first_taken().ok_or("no claim took the invocation")? - enqueued);
            script_time.push(round.time());
            claims.push(round.claims());
        }
        serving.abort();
        for watcher in &watchers {
            watcher.abort();
        }
        writeln!(
            std::io::stdout(),
            "queue wake, {registrations} registrations{behind}: claim scripts per enqueue {claims:?}"
        )?;
        rows.push(summarize(
            &format!("queue wake, {registrations} registrations{behind}: enqueue until claimed"),
            &until_claimed,
            None,
        )?);
        rows.push(summarize(
            &format!(
                "queue wake, {registrations} registrations{behind}: the claim scripts of the wake, summed"
            ),
            &script_time,
            None,
        )?);
    }
    Ok(rows)
}
