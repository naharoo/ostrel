//! The queue wake, measured in process against the Backend port: one enqueue with idle registrations of one group
//! holding credits, woken by the node's own `QueueWakes` as a node wakes the registrations of its Sessions. A registration claims
//! when its feed wakes it, goes on from each claim's continuation while there is one (as a Session's loop does)
//! and tells the wake how every claim ended.

use std::io::Write as _;
use std::num::NonZeroU64;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::StreamExt as _;
use ostrel_backend::types::{Channel, QueueGroup, Registration, SessionId, SpanId, Target};
use ostrel_backend::{Backend, SystemClock};
use ostrel_core::responders::{ClaimOutcome, QueueWakes};
use ostrel_gateway_proto::identifiers::{GroupName, OpId};
use tokio::sync::{mpsc, oneshot};
use tokio::task::{AbortHandle, JoinHandle};

use crate::costs::{backend_on, claim_of, parsed, queue_for, registration_of, unassigned_for};
use crate::keyspace::{BackendKind, Keyspace};
use crate::rig::BenchError;
use ostrel_bench::command_stats::CommandStats;
use ostrel_bench::decomposition::{CpuMicros, parse_redis_cpu, section_of};
use ostrel_bench::samples::{Row, summarize};
use ostrel_bench::wake_round::WakeRound;

pub(crate) const REGISTRATIONS: [usize; 3] = [10, 100, 1_000];
/// Invocations queued ahead that no registration of the group may take, which every claim passes over, and the
/// numbers of registrations measured behind them.
pub(crate) const BACKLOG: usize = 1_000;
const REGISTRATIONS_BEHIND_A_BACKLOG: [usize; 2] = [10, 100];
const ENQUEUES: usize = 7;
/// How long a round may run before it is said not to settle.
const BOUND: Duration = Duration::from_secs(30);
/// How long nothing may be reported, with every chain ended, for a round to be settled: more than the hold of a
/// wake, so that a wake handed on at the end of a chain has begun a chain by then.
const QUIET: Duration = Duration::from_millis(500);

/// With nothing takeable enqueued after the backlog: its sizes (under, over and far over what a claim reads in a
/// script), the registrations measured behind each, and the intervals each is watched.
const BACKLOGS_WITHOUT_ENQUEUES: [usize; 3] = [100, 300, 1_000];
const REGISTRATIONS_WITHOUT_ENQUEUES: [usize; 4] = [1, 2, 10, 100];
const WATCHED_INTERVALS: usize = 10;

struct LongWatch {
    backlog: usize,
    registrations: usize,
    intervals: usize,
}

/// One watch of ten-second intervals, over two minutes, of the smallest backlog a claim cannot read in a script.
const LONG_WATCH: LongWatch = LongWatch {
    backlog: 300,
    registrations: 10,
    intervals: 12,
};

struct Claimed {
    at: Instant,
    took: Duration,
    got: usize,
}

enum Report {
    ChainBegan,
    Claim(Claimed),
    ChainEnded,
}

/// The registrations of one group on one op, each an enrollment in a node's `QueueWakes` with credits, and the
/// reports of the claims the wake makes them make.
struct Herd {
    backend: Arc<dyn Backend>,
    op: OpId,
    group: GroupName,
    reports: mpsc::UnboundedReceiver<Report>,
    watchers: Vec<JoinHandle<()>>,
    serving: AbortHandle,
    kick: Option<oneshot::Sender<()>>,
}

impl Herd {
    /// `registrations` registrations of one group behind `backlog` invocations that only another group may take.
    /// The first begins a chain of claims when [`kick`](Self::kick) says so, as a Session does when it is first
    /// credited, and no registration waits for an enqueue to.
    async fn start(
        keys: Keyspace<'_>,
        registrations: usize,
        backlog: usize,
    ) -> Result<Self, BenchError> {
        let backend = backend_on(keys, "herd").await?;
        let op: OpId = parsed("acme.orders.v1.Orders/Create")?;
        let group: GroupName = parsed("herd")?;
        let elsewhere: GroupName = parsed("elsewhere")?;
        let mut queuing = tokio::task::JoinSet::new();
        for _ in 0..backlog {
            let (backend, op, elsewhere) = (Arc::clone(&backend), op.clone(), elsewhere.clone());
            queuing.spawn(async move {
                queue_for(backend.as_ref(), &op, unassigned_for(&elsewhere))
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
        })
        .abort_handle();
        let (report, reports) = mpsc::unbounded_channel();
        let (kick, kicked) = oneshot::channel();
        let mut kicked = Some(kicked);
        let mut watchers = Vec::new();
        for index in 0..registrations {
            let session = SessionId::try_from(format!("session-{index}"))?;
            let registration = registration_of(&group, &op, &session);
            backend.register(registration.clone()).await?;
            let enrollment = wakes.enroll(registration.reg_id, &group, std::slice::from_ref(&op));
            enrollment.credited(true);
            let channels = [
                Channel::Queue {
                    op: op.clone(),
                    group: QueueGroup::Group(group.clone()),
                },
                Channel::Queue {
                    op: op.clone(),
                    group: QueueGroup::Unassigned,
                },
            ];
            let feed = wakes
                .open_feed(backend.as_ref(), enrollment.feed_ticket(), &channels)
                .await?;
            let watcher = Watcher {
                backend: Arc::clone(&backend),
                report: report.clone(),
                op: op.clone(),
                registration,
                enrollment,
                index,
            };
            watchers.push(tokio::spawn(watcher.run(feed, kicked.take())));
        }
        Ok(Self {
            backend,
            op,
            group,
            reports,
            watchers,
            serving,
            kick: Some(kick),
        })
    }

    fn kick(&mut self) -> Result<(), BenchError> {
        match self.kick.take() {
            Some(kick) => kick
                .send(())
                .map_err(|()| "the registration to kick had stopped".into()),
            None => Ok(()),
        }
    }

    /// One invocation of the op that only another group may take.
    async fn enqueue_for_another_group(&self) -> Result<(), BenchError> {
        let elsewhere: GroupName = parsed("elsewhere")?;
        queue_for(self.backend.as_ref(), &self.op, unassigned_for(&elsewhere)).await?;
        Ok(())
    }

    /// One invocation of the group's op that its registrations may take.
    async fn enqueue_takeable(&self) -> Result<(), BenchError> {
        queue_for(
            self.backend.as_ref(),
            &self.op,
            Target::Group {
                branch: ostrel_gateway_proto::identifiers::Branch::Unicast,
                group: self.group.clone(),
                span_id: SpanId::from_nonzero(NonZeroU64::MIN),
            },
        )
        .await?;
        Ok(())
    }

    fn stop(self) {
        self.serving.abort();
        for watcher in &self.watchers {
            watcher.abort();
        }
    }
}

/// One registration: it claims when its feed wakes it, and when it is kicked.
struct Watcher {
    backend: Arc<dyn Backend>,
    report: mpsc::UnboundedSender<Report>,
    op: OpId,
    registration: Registration,
    enrollment: ostrel_core::responders::Enrollment,
    index: usize,
}

impl Watcher {
    async fn run(
        self,
        mut feed: impl futures_util::Stream + Unpin,
        kicked: Option<oneshot::Receiver<()>>,
    ) {
        let mut round = 0_usize;
        if let Some(kicked) = kicked
            && kicked.await.is_ok()
            && self.chain(&mut round).await.is_err()
        {
            return;
        }
        while feed.next().await.is_some() {
            if self.chain(&mut round).await.is_err() {
                return;
            }
        }
    }

    /// The claims one wake makes: each goes on from the continuation of the one before while there is one, and
    /// each ends as the wake is told, which is what the loop of a Session does between its frames.
    async fn chain(&self, round: &mut usize) -> Result<(), ()> {
        drop(self.report.send(Report::ChainBegan));
        let mut continuation = None;
        loop {
            let Ok(mut request) =
                claim_of(&self.registration, &format!("claim-{}-{round}", self.index))
            else {
                return Err(());
            };
            *round += 1;
            request.continuation = continuation.take();
            self.enrollment.claim_began();
            let started = Instant::now();
            let Ok(claimed) = self.backend.claim_invocations(request).await else {
                self.enrollment.claim_ended(ClaimOutcome::Failed);
                return Err(());
            };
            let at = Instant::now();
            let got = claimed.invocations.len();
            self.enrollment.claim_ended(if got > 0 {
                ClaimOutcome::Took(vec![self.op.clone()])
            } else if claimed.continuation.is_some() {
                ClaimOutcome::Unfinished
            } else if claimed.passed_over {
                ClaimOutcome::PassedOver
            } else {
                ClaimOutcome::TookNothing
            });
            drop(self.report.send(Report::Claim(Claimed {
                at,
                took: at - started,
                got,
            })));
            continuation = claimed.continuation;
            if continuation.is_none() {
                drop(self.report.send(Report::ChainEnded));
                return Ok(());
            }
        }
    }
}

/// The round that followed an enqueue, and whether it settled within [`BOUND`].
struct Round {
    round: WakeRound,
    settled: bool,
}

/// Reads reports until the round is settled and quiet, or [`BOUND`] has passed.
async fn settle(reports: &mut mpsc::UnboundedReceiver<Report>) -> Result<Round, BenchError> {
    let deadline = tokio::time::Instant::now() + BOUND;
    let mut round = WakeRound::new();
    loop {
        let wait = if round.is_settled() {
            QUIET
        } else {
            deadline.saturating_duration_since(tokio::time::Instant::now())
        };
        match tokio::time::timeout(wait, reports.recv()).await {
            Ok(Some(Report::ChainBegan)) => round.chain_began(),
            Ok(Some(Report::ChainEnded)) => round.chain_ended(),
            Ok(Some(Report::Claim(Claimed { at, took, got }))) => round.record(at, took, got),
            Ok(None) => return Err("every registration stopped claiming".into()),
            Err(_elapsed) => {
                let settled = round.is_settled();
                return Ok(Round { round, settled });
            }
        }
    }
}

/// For each of `REGISTRATIONS`, `ENQUEUES` enqueues of one invocation for the group, each made after the wake of
/// the one before had gone as far as it goes: the time from the enqueue until some claim took the invocation, the
/// claim scripts the wake ran for it and the time they took in all. A wake that does not settle within the bound
/// is said so with what it ran, and its configuration measures no more.
pub(crate) async fn queue_wake_herd(keys: Keyspace<'_>) -> Result<Vec<Row>, BenchError> {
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
        let mut herd = Herd::start(keys, registrations, backlog).await?;
        let mut until_claimed = Vec::new();
        let mut script_time = Vec::new();
        let mut claims = Vec::new();
        let mut chains = Vec::new();
        let mut unsettled = None;
        for enqueue in 1..=ENQUEUES {
            let enqueued = Instant::now();
            herd.enqueue_takeable().await?;
            let Round { round, settled } = settle(&mut herd.reports).await?;
            if !settled {
                let taken = round.first_taken().map_or_else(
                    || "not taken".to_owned(),
                    |at| format!("taken after {} ms", (at - enqueued).as_millis()),
                );
                unsettled = Some((enqueue, round.claims(), round.open_chains(), taken));
                break;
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
            chains.push(round.chains());
        }
        herd.stop();
        if let Some((enqueue, claim_scripts, open, taken)) = unsettled {
            writeln!(
                std::io::stdout(),
                "queue wake, {registrations} registrations{behind}: enqueue {enqueue} did not settle within {} s: the invocation was {taken}, {claim_scripts} claim scripts, {open} chains still running; earlier enqueues: claim scripts {claims:?}",
                BOUND.as_secs()
            )?;
            continue;
        }
        writeln!(
            std::io::stdout(),
            "queue wake, {registrations} registrations{behind}: claim scripts per enqueue {claims:?}, chains per enqueue {chains:?}"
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
    queue_wake_without_enqueues(keys).await?;
    Ok(rows)
}

/// What starts the claims of a group behind a backlog it cannot take, when nothing takeable is enqueued: the
/// first claim of a registration that was just credited, or one more invocation queued for another group, which
/// the unassigned queue's notification wakes every group of the op for.
#[derive(Debug, Clone, Copy)]
enum Start {
    FirstClaim,
    EnqueueForAnotherGroup,
}

impl Start {
    fn describe(self) -> &'static str {
        match self {
            Self::FirstClaim => "the first claim of a credited registration",
            Self::EnqueueForAnotherGroup => "one more invocation queued for another group",
        }
    }
}

/// Whether the claims of a group stop on their own behind a backlog it cannot take, with nothing takeable
/// enqueued: after one start, the claims of each interval are counted, and the chains still running at the
/// end.
async fn watched(
    keys: Keyspace<'_>,
    registrations: usize,
    backlog: usize,
    start: Start,
    intervals: usize,
    interval: Duration,
) -> Result<(), BenchError> {
    let mut herd = Herd::start(keys, registrations, backlog).await?;
    let before = counted_of(keys).await?;
    match start {
        Start::FirstClaim => herd.kick()?,
        Start::EnqueueForAnotherGroup => herd.enqueue_for_another_group().await?,
    }
    let mut per_interval = Vec::new();
    let mut round = WakeRound::new();
    for _interval in 0..intervals {
        let before = round.claims();
        let until = tokio::time::Instant::now() + interval;
        while let Ok(Some(report)) = tokio::time::timeout_at(until, herd.reports.recv()).await {
            match report {
                Report::ChainBegan => round.chain_began(),
                Report::ChainEnded => round.chain_ended(),
                Report::Claim(Claimed { at, took, got }) => round.record(at, took, got),
            }
        }
        per_interval.push(round.claims() - before);
    }
    let after = counted_of(keys).await?;
    herd.stop();
    let watched_for = (interval * u32::try_from(intervals)?).as_secs();
    let counted = match (before, after) {
        (Some(Counted::Redis(before)), Some(Counted::Redis(after))) => {
            let ran = after.since(&before)?;
            format!(
                "Redis ran {} scripts for {} ms of script time and used {} ms of CPU in {watched_for} s",
                ran.calls,
                ran.script_micros / 1_000,
                ran.cpu_micros / 1_000,
            )
        }
        (Some(Counted::Postgres(before)), Some(Counted::Postgres(after))) => {
            after.since(&before)?.line(&format!("{watched_for} s"))
        }
        _not_read => "the server's own counters are not read for this Backend".to_owned(),
    };
    writeln!(
        std::io::stdout(),
        "queue wake, nothing takeable enqueued, {backlog} passed-over invocations, {registrations} registrations, started by {}: claims in each {} s {per_interval:?}, {} chains begun, {} running at the end; {counted}",
        start.describe(),
        interval.as_secs(),
        round.chains(),
        round.open_chains(),
    )?;
    Ok(())
}

/// What Redis itself counted: the scripts it ran, the microseconds they took, and its CPU.
struct Scripts {
    commands: CommandStats,
    cpu: CpuMicros,
}

struct ScriptsRan {
    calls: u64,
    script_micros: u64,
    cpu_micros: u64,
}

impl Scripts {
    fn since(&self, earlier: &Self) -> Result<ScriptsRan, BenchError> {
        let ran = self.commands.since(&earlier.commands)?;
        let (calls, script_micros) = ran
            .iter()
            .filter(|(name, _stat)| matches!(*name, "eval" | "evalsha" | "fcall"))
            .fold((0, 0), |(calls, micros), (_name, stat)| {
                (calls + stat.calls, micros + stat.usec)
            });
        Ok(ScriptsRan {
            calls,
            script_micros,
            cpu_micros: self.cpu.since(earlier.cpu)?.total(),
        })
    }
}

/// What the server of a keyspace has counted so far.
enum Counted {
    Redis(Scripts),
    Postgres(ostrel_bench::postgres_reading::Reading),
}

/// What the server of `keys` counted so far; `None` for a Backend the benchmark did not start, whose counters it
/// does not read.
async fn counted_of(keys: Keyspace<'_>) -> Result<Option<Counted>, BenchError> {
    match (keys.kind, keys.server) {
        (BackendKind::Postgres, Some(server)) => Ok(Some(Counted::Postgres(
            ostrel_bench::postgres_reading::read(server).await?,
        ))),
        (BackendKind::Postgres, None) => Ok(None),
        (BackendKind::Redis, _server) => Ok(Some(Counted::Redis(scripts_of(keys).await?))),
    }
}

/// What Redis counted so far.
async fn scripts_of(keys: Keyspace<'_>) -> Result<Scripts, BenchError> {
    let report = ostrel_bench::valkey_reading::info_of(keys.url, "everything").await?;
    let section = |name: &str| {
        section_of(&report, name)
            .ok_or_else(|| format!("the INFO report of Redis has no {name} section"))
    };
    Ok(Scripts {
        commands: CommandStats::parse(&section("Commandstats")?)?,
        cpu: parse_redis_cpu(&section("CPU")?)?,
    })
}

async fn queue_wake_without_enqueues(keys: Keyspace<'_>) -> Result<(), BenchError> {
    for backlog in BACKLOGS_WITHOUT_ENQUEUES {
        for registrations in REGISTRATIONS_WITHOUT_ENQUEUES {
            for start in [Start::FirstClaim, Start::EnqueueForAnotherGroup] {
                watched(
                    keys,
                    registrations,
                    backlog,
                    start,
                    WATCHED_INTERVALS,
                    Duration::from_secs(1),
                )
                .await?;
            }
        }
    }
    watched(
        keys,
        LONG_WATCH.registrations,
        LONG_WATCH.backlog,
        Start::FirstClaim,
        LONG_WATCH.intervals,
        Duration::from_secs(10),
    )
    .await
}
