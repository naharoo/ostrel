//! A cluster of `ostrel serve` processes on one Redis, with the clients and responders that talk to it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use ostrel_backend::types::{ExpiryKind, SweepKind};
use ostrel_contract_fixtures::billing_contract::{Invoices, pb as billing};
use ostrel_contract_fixtures::example_contract::{DESCRIPTOR_SET, PACKAGE};
use ostrel_sdk::test_hooks::AfterDial;
use ostrel_sdk::{
    Call, Client, ClientError, ClientId, ClientSecret, Completion, Config, Credentials, Endpoint,
    Time, Wait,
};
use prost::Message as _;
use serde_json::{Value, json};
use tokio::process::Command;

use crate::armed_loops::{
    Answer, WaitSeen, asleep_after, every_instance_asleep_after, exactly_asleep_after,
    exactly_present, fresh_instances_asleep, instances_all_asleep, sleeps_of, tally_at_least,
    wait_seen, wakes_settled,
};
use crate::config_options::{ADMIN_SUBJECT, OptionsError, SigningKey};
use crate::file_time::FileTime;
use crate::issuer::{Issuer, IssuerError, now_seconds};
use crate::node::{ExitError, Launch, Node, StartError};
use crate::node_config::{
    CLIENT_ID, CLIENT_SECRET, Extra, NodeConfig, RedisSentinels, SIGNING_KEYS_VAR, Timing,
};
use crate::ports::Ports;
use crate::proxy::Proxy;
use crate::raw_client::{RawClient, RawError};
use crate::reaper_passes::{longest_reaper_wait, longest_sweeper_wait, passes_over, sweeps_over};
use crate::redis::{Limits, Redis, RedisUnavailable, ReplicaFailure, Server};
use crate::registration_credits::{renewed, served};
use crate::responder_args::{FollowedClock, ResponderArgs};
use crate::responder_process::{Liveness, ResponderProcess};
use crate::sentinel::{MASTER_NAME, Sentinels};
use crate::session_fence::{Dead, Ended, LiveSession, Surviving, the_one_live_session};
use crate::shared_clock::{
    CLOCK_FILE_NAME, CLOCK_FILE_VAR, CLOCK_TOKEN_VAR, ClockFile, ClockFileError, FileClock,
};
use crate::wait::{GRACE, Stalled, bounded, until};
use ostrel_values::Ts;

/// The environment variable the CLI reads its control token from.
const CONTROL_TOKEN_VAR: &str = "OSTREL_TOKEN";

/// A replica of `redis`, and three Sentinels over both.
async fn watched_by_sentinels(redis: &Redis) -> Result<(Redis, Sentinels), ClusterError> {
    let replica = redis.start_replica(GRACE).await?;
    let sentinels = Sentinels::start(redis, GRACE * 3).await?;
    Ok((replica, sentinels))
}

/// What a cluster is made of.
#[derive(Debug, Clone)]
pub struct ClusterOptions {
    pub node_binary: PathBuf,
    pub responder_binary: PathBuf,
    pub nodes: usize,
    pub timing: Timing,
    pub extra: Extra,
    pub server: Server,
}

impl ClusterOptions {
    pub fn new(node_binary: &str, responder_binary: &str, nodes: usize) -> Self {
        Self {
            node_binary: node_binary.into(),
            responder_binary: responder_binary.into(),
            nodes,
            timing: Timing::default(),
            extra: Extra::default(),
            server: Server::default(),
        }
    }

    /// The nodes claim for a registration only when something asks them to (a grant, a wake, an opened queue
    /// watch), never at a claim tick, and say at debug level when a registration's claims settled, which
    /// [`Cluster::until_claims_settled`] waits for. The poll interval this puts out of reach drives more than the
    /// claim tick: a Session's reopen of a closed queue watch and its interrupt for gaps, the delay before a node
    /// subscribes to the stop notices again, a waiting party's poll of its call and the HTTP edge's poll. A scenario
    /// on these options relies on notifications alone, and stalls where one is lost.
    #[must_use]
    pub fn claiming_only_when_asked(mut self) -> Self {
        self.timing.poll_interval = CLAIM_TICKS_OUT_OF_REACH;
        self.extra.log_level = Some("debug".to_owned());
        self
    }
}

/// A claim tick no scenario lives to see.
const CLAIM_TICKS_OUT_OF_REACH: Duration = Duration::from_hours(24);

/// What a node says, at debug level, when a registration's claim ended with nothing more wanted for it and its
/// queue watch open, with the credits its seat holds then (`unpromised`).
pub const CLAIMS_SETTLED: &str =
    "a registration's claim ended with nothing more wanted for it and its queue watch open";

/// The credits held by the seat of `reg_id` each time `lines` say its claims settled, in order.
fn settled_lines(lines: &[String], reg_id: &str) -> Vec<Option<u64>> {
    lines
        .iter()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|line| {
            line.get("msg").and_then(Value::as_str) == Some(CLAIMS_SETTLED)
                && line.get("reg_id").and_then(Value::as_str) == Some(reg_id)
        })
        .map(|line| line.get("unpromised").and_then(Value::as_u64))
        .collect()
}

/// How many times a node said each registration's claims settled, by registration id.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClaimsSettled(BTreeMap<String, usize>);

/// What the last ask of a node's probe, during a wait for its live instances of a loop, came to.
#[derive(Debug)]
pub enum LastProbe {
    NotAsked,
    /// The probe answered; these are the instances of the loop it listed.
    Held(Vec<String>),
    /// The probe gave no answer, for this reason.
    Unanswered(String),
}

impl std::fmt::Display for LastProbe {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAsked => write!(formatter, "never asked"),
            Self::Held(instances) => write!(formatter, "answered, holding {instances:?}"),
            Self::Unanswered(reason) => write!(formatter, "gave no answer ({reason})"),
        }
    }
}

/// Why a cluster did not come up, or a step of a scenario did not hold.
#[derive(Debug, thiserror::Error)]
pub enum ClusterError {
    #[error(transparent)]
    Redis(#[from] RedisUnavailable),
    #[error(transparent)]
    Postgres(#[from] crate::postgres::PostgresUnavailable),
    #[error(transparent)]
    Replica(#[from] ReplicaFailure),
    #[error(transparent)]
    Options(#[from] OptionsError),
    #[error(transparent)]
    Clock(#[from] ClockFileError),
    #[error("the cluster was not started with a manual clock")]
    NoManualClock,
    #[error(transparent)]
    JumpPastTheLease(#[from] crate::lease_jump::JumpPastTheLease),
    #[error(
        "a registration serving {op} lapsed in the jump of the clock and its responder registered again, in the Sessions {new:?}"
    )]
    RegistrationsLapsed { op: String, new: Vec<String> },
    #[error(
        "the lease of the attempt of the killed responder on {call_id} ends at {end}, past {reached}, where the second jump of the clock reaches: it was renewed after the kill"
    )]
    DeadAttemptRenewed {
        call_id: String,
        end: u64,
        reached: u64,
    },
    #[error(
        "the leases of the surviving attempts on {call_id} end at {ends:?} and {wanted} were to end at {floor} or later: the heartbeat did not rebind them"
    )]
    SurvivorNotRebound {
        call_id: String,
        ends: Vec<u64>,
        wanted: usize,
        floor: u64,
    },
    #[error(
        "the Sessions {live:?} hold registrations of the group {group} serving {op} and none has ended: exactly one was to be told as a responder's"
    )]
    SessionNotTold {
        op: String,
        group: String,
        live: Vec<String>,
    },
    #[error(transparent)]
    Issuer(#[from] IssuerError),
    #[error("the cluster has no client `{0}` with a way for the harness to authenticate as it")]
    UnknownClient(String),
    #[error(transparent)]
    Node(#[from] StartError),
    #[error("the working directory of the cluster cannot be made: {0}")]
    Directory(std::io::Error),
    #[error("`ostrel migrate` failed: {0}")]
    Migrate(String),
    #[error(transparent)]
    Stalled(#[from] Stalled),
    #[error(
        "the node {node} did not come to hold exactly {wanted} live instances of `{label}`: {stalled}; the last ask of its probe: {last}"
    )]
    InstancesNotLive {
        node: usize,
        label: String,
        wanted: usize,
        last: LastProbe,
        stalled: Stalled,
    },
    #[error(transparent)]
    Exit(#[from] ExitError),
    #[error(transparent)]
    Client(#[from] ClientError),
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Raw(#[from] RawError),
    #[error("the control port cannot be reached: {0}")]
    Control(#[from] reqwest::Error),
}

/// What the control port answered to a contract push or check.
#[derive(Debug, Clone, PartialEq)]
pub struct ControlAnswer {
    pub status: u16,
    pub body: Value,
}

/// What a run of the node's binary as a command printed and exited with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliRun {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// A responder process that follows the manual clock: the launch it acknowledges the moves under, and whether
/// its process still runs.
#[derive(Clone)]
struct FollowedResponder {
    launch: String,
    liveness: Liveness,
}

/// Nodes, the issuer of a test and the directory the config files live in: what a cluster has whichever Backend
/// its nodes share.
pub struct Deployment {
    pub issuer: Issuer,
    /// The issuer of the client assertions, when the options name a federation.
    pub federated_issuer: Option<Issuer>,
    clock: Option<ClockFile>,
    /// The clocks of the callers this cluster made on its manual clock, which every move reaches.
    callers: std::sync::Mutex<Vec<Arc<FileClock>>>,
    /// The launches of the responder processes that follow the manual clock, which every move is told to.
    responders: std::sync::Mutex<Vec<FollowedResponder>>,
    pub nodes: Vec<Node>,
    launch: Launch,
    responder_binary: PathBuf,
    http: reqwest::Client,
}

/// Whether a deployment runs `ostrel migrate` before its nodes start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Migration {
    Run,
    /// For a scenario whose subject is a node that finds the layout missing, or already written.
    Skip,
}

/// A [`Deployment`] on a Redis of its own.
pub struct Cluster {
    pub redis: Redis,
    /// The shards after `redis`, when the cluster was started on several; each its own server.
    pub more_shards: Vec<Redis>,
    /// The replica of `redis` that three Sentinels watch with it, when the cluster was started behind Sentinels.
    pub replica: Option<Box<Redis>>,
    /// The Sentinels the nodes find the primary through, when the cluster was started behind them.
    pub sentinels: Option<Box<Sentinels>>,
    deployment: Deployment,
}

impl std::ops::Deref for Cluster {
    type Target = Deployment;

    fn deref(&self) -> &Deployment {
        &self.deployment
    }
}

impl std::ops::DerefMut for Cluster {
    fn deref_mut(&mut self) -> &mut Deployment {
        &mut self.deployment
    }
}

impl Cluster {
    /// Starts Redis, migrates it, and starts `options.nodes` nodes that all answer `/readyz` with 200.
    pub async fn start(options: ClusterOptions) -> Result<Self, ClusterError> {
        Self::start_limited(options, None).await
    }

    /// As [`Cluster::start`], on a Redis that may use at most `limits` of the machine, when there are any.
    pub async fn start_limited(
        options: ClusterOptions,
        limits: Option<Limits>,
    ) -> Result<Self, ClusterError> {
        Box::pin(Self::start_on(options, limits, false, 1)).await
    }

    /// As [`Cluster::start_limited`], on `shards` servers, each held to `limits`, that the nodes list as the shards of
    /// `backend.redis`; `redis` is the first.
    ///
    /// # Errors
    ///
    /// No shard asked for, or a server that does not start.
    pub async fn start_sharded(
        options: ClusterOptions,
        limits: Option<Limits>,
        shards: usize,
    ) -> Result<Self, ClusterError> {
        Box::pin(Self::start_on(options, limits, false, shards)).await
    }

    /// As [`Cluster::start`], with a replica of the Redis and three Sentinels over both that the nodes reach the
    /// primary through, in `backend.redis.mode: sentinel`.
    pub async fn start_behind_sentinels(options: ClusterOptions) -> Result<Self, ClusterError> {
        Box::pin(Self::start_on(options, None, true, 1)).await
    }

    /// What the timer of the SDK named `wait` has done in this process.
    pub fn sdk_wait(wait: Wait) -> WaitSeen {
        Deployment::sdk_wait(wait)
    }

    async fn start_on(
        options: ClusterOptions,
        limits: Option<Limits>,
        behind_sentinels: bool,
        shards: usize,
    ) -> Result<Self, ClusterError> {
        let mut options = options;
        if shards == 0 {
            return Err(io_error("a cluster needs at least one shard"));
        }
        let redis = Redis::start_limited(options.server, limits).await?;
        let mut more_shards = Vec::with_capacity(shards - 1);
        for _shard in 1..shards {
            more_shards.push(Redis::start_limited(options.server, limits).await?);
        }
        options.extra.redis_more_shards = more_shards
            .iter()
            .map(|shard| shard.url().to_owned())
            .collect();
        let (replica, sentinels) = if behind_sentinels {
            let (replica, sentinels) = Box::pin(watched_by_sentinels(&redis)).await?;
            options.extra.redis_sentinels = Some(RedisSentinels {
                master_name: MASTER_NAME.to_owned(),
                nodes: sentinels.nodes(),
            });
            (Some(Box::new(replica)), Some(Box::new(sentinels)))
        } else {
            (None, None)
        };
        let deployment = Deployment::start(options, redis.url(), Migration::Run).await?;
        Ok(Self {
            redis,
            more_shards,
            replica,
            sentinels,
            deployment,
        })
    }
}

/// The issuer of the client assertions that the options name a federation of, bound into them, after the options
/// are checked, and the Redis settings are refused beside a Postgres Backend.
async fn federated_issuer_of(options: &mut ClusterOptions) -> Result<Option<Issuer>, ClusterError> {
    let issuer = match options.extra.options.federation.as_mut() {
        Some(federation) => {
            let issuer = Issuer::start().await?;
            federation.bind(&issuer.issuer(), &issuer.jwks_uri());
            Some(issuer)
        }
        None => None,
    };
    options.extra.options.validate(&options.timing)?;
    options.extra.validate_backend(options.server)?;
    Ok(issuer)
}

impl Deployment {
    /// Refuses options that cannot make a cluster on the Backend the options name, binds the federation they name,
    /// writes the config of the nodes, migrates the Backend at `backend_url` with `ostrel migrate` and starts
    /// `options.nodes` nodes that all answer `/readyz` with 200.
    pub async fn start(
        mut options: ClusterOptions,
        backend_url: &str,
        migration: Migration,
    ) -> Result<Self, ClusterError> {
        let federated_issuer = federated_issuer_of(&mut options).await?;
        let issuer = Issuer::start_serving(if options.extra.control_trusts_clients {
            options
                .extra
                .options
                .signing_keys
                .iter()
                .map(SigningKey::public_jwk)
                .collect()
        } else {
            Vec::new()
        })
        .await?;
        let dir = std::env::temp_dir().join(format!("ostrel-e2e-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&dir).map_err(ClusterError::Directory)?;
        let launch = Launch {
            binary: options.node_binary,
            dir,
            cluster_name: format!("e2e-{}", uuid::Uuid::now_v7().simple()),
            backend_url: backend_url.to_owned(),
            control_issuer: issuer.issuer(),
            control_jwks_uri: issuer.jwks_uri(),
            timing: options.timing,
            extra: options.extra,
        };
        let clock = if launch.extra.options.manual_clock {
            Some(ClockFile::create(launch.dir.join(CLOCK_FILE_NAME))?)
        } else {
            None
        };
        if migration == Migration::Run {
            migrate(&launch).await?;
        }
        let nodes = started_together(&launch, backend_url, options.nodes).await?;
        Ok(Self {
            issuer,
            federated_issuer,
            clock,
            callers: std::sync::Mutex::new(Vec::new()),
            responders: std::sync::Mutex::new(Vec::new()),
            nodes,
            launch,
            responder_binary: options.responder_binary,
            http: reqwest::Client::new(),
        })
    }

    /// Moves the time of every node, and of the Backend they take their time from, forward by `by`, and answers
    /// once every running node has read Backend time again, so that the timestamps a node computes itself, the
    /// deadline of a call it admits among them, are in the new time as well. A node that exited is not waited
    /// for; one that starts later reads the moved clock as it starts. The Backend's own expiries follow at once.
    pub async fn advance_clock(&self, by: Duration) -> Result<(), ClusterError> {
        let reached = self.move_clock(by).await?;
        self.until_every_node_read_clock(reached).await
    }

    /// Moves the clock file by `by` and tells no node, so that no node reads the move until something nudges it:
    /// the state every node is in between the nudge of [`Deployment::move_clock`] and the moment its probe thread
    /// has adopted the move, held open for as long as the scenario needs.
    pub fn move_clock_without_telling_the_nodes(&self, by: Duration) -> Result<(), ClusterError> {
        let clock = self.clock.as_ref().ok_or(ClusterError::NoManualClock)?;
        Ok(clock.advance(by)?)
    }

    /// The time the Backend and every node read now: the time the clock started at, plus every advance since.
    pub fn clock_now(&self) -> Result<Ts, ClusterError> {
        let clock = self.clock.as_ref().ok_or(ClusterError::NoManualClock)?;
        let started = clock
            .started_at()
            .ok_or_else(|| ClockFileError::Io("the clock file records no start".to_owned()))?;
        let offset = i64::try_from(clock.offset()?.as_micros())
            .map_err(|_overflow| ClockFileError::Overflow)?;
        Ts::try_from(started.unix_micros() + offset)
            .map_err(|_before| ClusterError::Clock(ClockFileError::Overflow))
    }

    /// Moves the clock by `by` and answers with the offset it reached, without waiting for any node to read it:
    /// a node whose Backend command is held cannot. The clocks of the callers made on the manual clock move
    /// before it answers, and it waits for each responder that follows the manual clock, and is still there, to
    /// acknowledge the move.
    pub async fn move_clock(&self, by: Duration) -> Result<Duration, ClusterError> {
        let clock = self.clock.as_ref().ok_or(ClusterError::NoManualClock)?;
        clock.advance(by)?;
        let moved_to = clock.offset()?;
        for caller in lock(&self.callers).iter() {
            caller.adopt(moved_to).map_err(ClockFileError::from)?;
        }
        let followed = lock(&self.responders).clone();
        for responder in &followed {
            // A responder that ended is no one to wait for, however it ended: its probe may refuse, hold no
            // port, or be held by another process that took the port.
            clock
                .until_acknowledged(
                    "a responder reading the moved clock",
                    &responder.launch,
                    moved_to,
                    || responder.liveness.is_running(),
                    GRACE,
                )
                .await?;
        }
        for node in self.nodes.iter().filter(|node| node.pid().is_some()) {
            clock
                .nudge_a_node_that_may_be_ending(
                    node.launch_token(),
                    || node.pid().is_none(),
                    GRACE,
                )
                .await?;
        }
        Ok(clock.offset()?)
    }

    /// Answers once every running node has read the clock at `reached` or later.
    pub async fn until_every_node_read_clock(&self, reached: Duration) -> Result<(), ClusterError> {
        let clock = self.clock.as_ref().ok_or(ClusterError::NoManualClock)?;
        for node in &self.nodes {
            until("a node reading the advanced clock", GRACE, || async move {
                match node.pid() {
                    Some(_) => (clock.acknowledged(node.launch_token())? >= reached).then_some(()),
                    None => Some(()),
                }
            })
            .await?;
        }
        Ok(())
    }

    /// Kills `responder`, whose Session is `session`, and answers once a node has logged the end of that
    /// Session, so that no frame of the responder is handled from then on. A responder behind `front` has its
    /// connection through the relay cut as well: the relay may hold frames of it that it would otherwise still
    /// deliver.
    pub async fn kill_responder(
        &self,
        responder: &mut ResponderProcess,
        front: Option<&Proxy>,
        session: &LiveSession,
    ) -> Result<Ended, ClusterError> {
        responder.kill().await?;
        if let Some(front) = front {
            front.cut_connections();
        }
        until(
            "the node ending the killed responder's Session",
            GRACE,
            || async {
                self.ended_sessions()
                    .contains(session.as_str())
                    .then_some(())
            },
        )
        .await?;
        Ok(Ended::witnessed())
    }

    fn ended_sessions(&self) -> BTreeSet<String> {
        self.nodes
            .iter()
            .flat_map(|node| crate::session_fence::ended_sessions(&node.logs.lines()))
            .collect()
    }

    /// The Backend's time in microseconds: the clock's start (the system clock where it flows) moved by the manual
    /// clock's offset, which is what the nodes hand the Backend.
    /// The Backend's time, in microseconds since the epoch, by the clock of the nodes.
    pub fn backend_micros(&self) -> Result<u64, ClusterError> {
        let offset = match &self.clock {
            Some(clock) => clock.offset()?,
            None => Duration::ZERO,
        };
        let since_epoch = match self.clock.as_ref().and_then(ClockFile::started_at) {
            Some(start) => {
                Duration::from_micros(u64::try_from(start.unix_micros()).map_err(io_error)?)
            }
            None => std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(io_error)?,
        };
        u64::try_from((since_epoch + offset).as_micros()).map_err(io_error)
    }

    /// A client of `node`, authenticated as the cluster's registered client, whose timers (the keepalive silence
    /// of its calls, the back-offs of its resubmissions and re-attaches, the renewal of its tokens) read the manual
    /// clock of the cluster: a move of the clock moves them, and `Cluster::until_sdk_asleep` says which are
    /// asleep.
    pub async fn client_on_the_manual_clock(&self, node: usize) -> Result<Client, ClusterError> {
        self.client_through_on_the_manual_clock(&self.node(node).data_endpoint(), node)
            .await
    }

    /// As [`Deployment::client_on_the_manual_clock`], of the gateway at `endpoint`, such as a proxy's, which asks
    /// `node` for its tokens.
    pub async fn client_through_on_the_manual_clock(
        &self,
        endpoint: &str,
        node: usize,
    ) -> Result<Client, ClusterError> {
        let file = self.clock.as_ref().ok_or(ClusterError::NoManualClock)?;
        let clock = Arc::new(FileClock::new(file.path())?);
        lock(&self.callers).push(Arc::clone(&clock));
        let secret = ClientSecret::try_from(self.secret_of(CLIENT_ID)?).map_err(io_error)?;
        let client_id: ClientId = CLIENT_ID.parse().map_err(io_error)?;
        let gateway: Endpoint = endpoint.parse().map_err(io_error)?;
        let tokens: Endpoint = self.node(node).data_endpoint().parse().map_err(io_error)?;
        Ok(Client::connect_with_time(
            &Config::new(gateway, Credentials::ClientSecret { client_id, secret })
                .with_token_endpoint(tokens.serving_tokens()),
            Time::new(FileTime::new(clock)),
        )
        .await?)
    }

    /// Answers once exactly `count` timers of the SDK named `wait` (see `ostrel_sdk::time::waits`) are asleep in
    /// this process, the callers made by [`Deployment::client_on_the_manual_clock`] among them.
    pub async fn until_sdk_asleep(&self, wait: Wait, count: usize) -> Result<(), ClusterError> {
        Ok(until(
            "the SDK's timers asleep on their waits",
            GRACE,
            || async move { Self::sdk_asleep(wait, count).then_some(()) },
        )
        .await?)
    }

    /// What the timer of the SDK named `wait` has done in this process.
    pub fn sdk_wait(wait: Wait) -> WaitSeen {
        wait_seen(
            &Answer {
                loops: ostrel_core::armed_waits::Waits::process().snapshot(),
                tallies: ostrel_core::armed_waits::Waits::process().tallies(),
            },
            wait,
        )
    }

    /// Answers once a wait of the SDK's timer `wait` began in this process and either is asleep or ran to its end:
    /// the state in which a scenario that has moved the clock knows the timer was reached, and whether its own
    /// next move has to carry it further.
    pub async fn until_sdk_wait_settled(&self, wait: Wait) -> Result<WaitSeen, ClusterError> {
        Ok(until(
            "a timer of the SDK having begun its wait",
            GRACE,
            || async move { Some(Self::sdk_wait(wait)).filter(WaitSeen::settled) },
        )
        .await?)
    }

    /// As [`Deployment::until_sdk_wait_settled`], in the responder process `responder`, which follows the manual
    /// clock.
    pub async fn until_responder_wait_settled(
        &self,
        responder: &ResponderProcess,
        wait: Wait,
    ) -> Result<WaitSeen, ClusterError> {
        let clock = self.clock.as_ref().ok_or(ClusterError::NoManualClock)?;
        let launch = responder.clock_token().ok_or(ClusterError::NoManualClock)?;
        Ok(until(
            "a responder's timer having begun its wait",
            GRACE,
            || async move {
                let answer = clock.answer_off_the_runtime(launch).await.ok()?;
                Some(wait_seen(&answer, wait)).filter(WaitSeen::settled)
            },
        )
        .await?)
    }

    /// What the timer named `wait` has done in the responder process `responder`, by asking it now.
    pub async fn responder_wait(
        &self,
        responder: &ResponderProcess,
        wait: Wait,
    ) -> Result<WaitSeen, ClusterError> {
        let clock = self.clock.as_ref().ok_or(ClusterError::NoManualClock)?;
        let launch = responder.clock_token().ok_or(ClusterError::NoManualClock)?;
        Ok(wait_seen(
            &clock.answer_off_the_runtime(launch).await?,
            wait,
        ))
    }

    /// Whether exactly `count` timers of the SDK named `wait` are asleep in this process now.
    pub fn sdk_asleep(wait: Wait, count: usize) -> bool {
        exactly_asleep_after(
            &ostrel_core::armed_waits::Waits::process().snapshot(),
            wait.as_str(),
            count,
            &BTreeMap::new(),
        )
        .is_some()
    }

    /// Answers once exactly `count` timers named `wait` are asleep in the responder process `responder`, which
    /// follows the manual clock.
    pub async fn until_responder_asleep(
        &self,
        responder: &ResponderProcess,
        wait: Wait,
        count: usize,
    ) -> Result<(), ClusterError> {
        Ok(until(
            "a responder's timers asleep on their waits",
            GRACE,
            || async move {
                self.responder_asleep(responder, wait, count)
                    .await
                    .ok()?
                    .then_some(())
            },
        )
        .await?)
    }

    /// Whether exactly `count` timers named `wait` are asleep in the responder process `responder` now, by asking
    /// it.
    pub async fn responder_asleep(
        &self,
        responder: &ResponderProcess,
        wait: Wait,
        count: usize,
    ) -> Result<bool, ClusterError> {
        let clock = self.clock.as_ref().ok_or(ClusterError::NoManualClock)?;
        let launch = responder.clock_token().ok_or(ClusterError::NoManualClock)?;
        let answer = clock.answer_off_the_runtime(launch).await?;
        Ok(exactly_asleep_after(&answer.loops, wait.as_str(), count, &BTreeMap::new()).is_some())
    }

    /// Starts a responder process of the group `group` that reaches the cluster through `node` and whose timers
    /// (its Session's heartbeat and silence against the lease, its reconnect back-off, the deadline of its
    /// handlers) read the manual clock of the cluster, as [`Deployment::client_on_the_manual_clock`] does for a
    /// caller.
    pub fn responder_on_the_manual_clock(
        &self,
        node: usize,
        group: &str,
        capacity: u32,
    ) -> Result<ResponderProcess, ClusterError> {
        self.responder_on_the_manual_clock_via(
            &self.node(node).data_endpoint(),
            &self.node(node).data_endpoint(),
            group,
            capacity,
        )
    }

    /// As [`Deployment::responder_on_the_manual_clock`], of the gateway at `endpoint`, such as a proxy's, with its
    /// tokens from the server at `token_server`.
    pub fn responder_on_the_manual_clock_via(
        &self,
        endpoint: &str,
        token_server: &str,
        group: &str,
        capacity: u32,
    ) -> Result<ResponderProcess, ClusterError> {
        let mut args = Self::responder_args(endpoint, group, capacity, false);
        args.token_endpoint = Some(format!("{token_server}/oauth2/token"));
        self.start_following_the_manual_clock(&args)
    }

    /// As [`Deployment::responder_on_the_manual_clock`], of a responder that also serves the `Feed` streaming ops of
    /// the orders contract: its heartbeat renews its registrations only when a scenario moves the clock, so the
    /// credits it advertises change only then.
    pub fn feed_responder_on_the_manual_clock(
        &self,
        node: usize,
        group: &str,
        capacity: u32,
    ) -> Result<ResponderProcess, ClusterError> {
        let mut args =
            Self::responder_args(&self.node(node).data_endpoint(), group, capacity, false);
        args.feed = true;
        self.start_following_the_manual_clock(&args)
    }

    fn start_following_the_manual_clock(
        &self,
        args: &ResponderArgs,
    ) -> Result<ResponderProcess, ClusterError> {
        let file = self.clock.as_ref().ok_or(ClusterError::NoManualClock)?;
        let launch = format!("responder-{}", uuid::Uuid::now_v7().simple());
        let clock = FollowedClock {
            file: file.path().display().to_string(),
            token: launch.clone(),
        };
        let process = ResponderProcess::start_following(&self.responder_binary, args, &clock)?;
        lock(&self.responders).push(FollowedResponder {
            launch,
            liveness: process.liveness(),
        });
        Ok(process)
    }

    /// Answers once the loop `label` of `node` sleeps on its wait, with the generation it sleeps at. A loop is
    /// asleep from the moment its wait is registered with the clock until a move reaches it, and a move
    /// acknowledged is a move whose woken loops read as awake, so a loop that reads asleep here has finished
    /// every pass it began and will pass only when the clock is moved by its wait.
    pub async fn until_asleep(&self, node: usize, label: &str) -> Result<u64, ClusterError> {
        self.until_asleep_after(node, label, 0).await
    }

    /// Answers once the loop `label` of `node` sleeps on its wait at a later generation than `after`: it was
    /// woken by a move, passed, and has read the clock again, so the next move is one it waits for.
    pub async fn until_asleep_after(
        &self,
        node: usize,
        label: &str,
        after: u64,
    ) -> Result<u64, ClusterError> {
        let clock = self.clock.as_ref().ok_or(ClusterError::NoManualClock)?;
        let token = self.node(node).launch_token();
        Ok(
            until("a node's loop asleep on its wait", GRACE, || async move {
                asleep_after(
                    &clock.answer_off_the_runtime(token).await.ok()?.loops,
                    label,
                    after,
                )
            })
            .await?,
        )
    }

    /// Answers once every live instance of the loop `kind` of `node` (every call stream's keepalive, every
    /// Session's claim tick) sleeps on its wait at a later generation than `after` holds for it, and there is
    /// one, with the generation each sleeps at. A move that lands while one instance is inside a pass is one
    /// that instance misses, so a scenario that moves the clock for every instance waits for all of them. An
    /// instance that has ended is not waited for.
    pub async fn until_every_instance_asleep_after(
        &self,
        node: usize,
        kind: &str,
        after: &BTreeMap<String, u64>,
    ) -> Result<BTreeMap<String, u64>, ClusterError> {
        let clock = self.clock.as_ref().ok_or(ClusterError::NoManualClock)?;
        let token = self.node(node).launch_token();
        Ok(until(
            "every instance of a node's loop asleep on its wait",
            GRACE,
            || async move {
                every_instance_asleep_after(
                    &clock.answer_off_the_runtime(token).await.ok()?.loops,
                    kind,
                    after,
                )
            },
        )
        .await?)
    }

    /// Answers once an instance of the loop `kind` of `node` that `known` does not name lives and every such
    /// instance sleeps on its wait: the claim loop of a Session the node took in after `known` was read, armed, so
    /// that a move of the clock lands on a Session the node holds and not on one it has yet to take in.
    pub async fn until_a_new_instance_asleep(
        &self,
        node: usize,
        kind: &str,
        known: &BTreeMap<String, u64>,
    ) -> Result<BTreeMap<String, u64>, ClusterError> {
        let clock = self.clock.as_ref().ok_or(ClusterError::NoManualClock)?;
        let token = self.node(node).launch_token();
        Ok(until(
            "an instance of a node's loop that was not there before, asleep on its wait",
            GRACE,
            || async move {
                fresh_instances_asleep(
                    &clock.answer_off_the_runtime(token).await.ok()?.loops,
                    kind,
                    known,
                )
            },
        )
        .await?)
    }

    /// Answers once exactly `count` instances of the loop `label` of `node` live (`attachment-poll:<call id>`, one
    /// per party waiting on the call) and every one sleeps on its wait at a later generation than `after` holds
    /// for it, with the generation each sleeps at. Fewer instances than `count` is an instance whose sleep is not
    /// armed yet, which a move would miss, so it is waited for; more is a failure that surfaces as the stall.
    pub async fn until_exactly_instances_asleep_after(
        &self,
        node: usize,
        label: &str,
        count: usize,
        after: &BTreeMap<String, u64>,
    ) -> Result<BTreeMap<String, u64>, ClusterError> {
        let clock = self.clock.as_ref().ok_or(ClusterError::NoManualClock)?;
        let token = self.node(node).launch_token();
        Ok(until(
            "the wanted number of instances of a node's loop asleep on its wait",
            GRACE,
            || async move {
                exactly_asleep_after(
                    &clock.answer_off_the_runtime(token).await.ok()?.loops,
                    label,
                    count,
                    after,
                )
            },
        )
        .await?)
    }

    /// As [`Deployment::until_exactly_instances_asleep_after`] for the first move.
    pub async fn until_exactly_instances_asleep(
        &self,
        node: usize,
        label: &str,
        count: usize,
    ) -> Result<BTreeMap<String, u64>, ClusterError> {
        self.until_exactly_instances_asleep_after(node, label, count, &BTreeMap::new())
            .await
    }

    /// Whether each live instance of the loop `label` of `node` sleeps on its wait, read once: an instance that
    /// lives and does not sleep has no wait armed, or is inside a pass.
    pub async fn instances_sleeping(
        &self,
        node: usize,
        label: &str,
    ) -> Result<Vec<bool>, ClusterError> {
        let clock = self.clock.as_ref().ok_or(ClusterError::NoManualClock)?;
        let token = self.node(node).launch_token();
        Ok(sleeps_of(
            &clock.answer_off_the_runtime(token).await?.loops,
            label,
        ))
    }

    /// Answers once exactly `count` instances of `label` live on `node`, asleep or not: the open watches of a call
    /// (`call-watch:<call id>`), which sleep on nothing.
    pub async fn until_exactly_instances_live(
        &self,
        node: usize,
        label: &str,
        count: usize,
    ) -> Result<(), ClusterError> {
        let clock = self.clock.as_ref().ok_or(ClusterError::NoManualClock)?;
        let token = self.node(node).launch_token();
        let last = std::sync::Mutex::new(LastProbe::NotAsked);
        let last_ref = &last;
        let stalled = match until(
            "the wanted number of instances live on a node",
            GRACE,
            || async move {
                let answered = clock.answer_off_the_runtime(token).await;
                let probed = match &answered {
                    Ok(answer) => LastProbe::Held(
                        answer
                            .loops
                            .keys()
                            .filter(|slot| slot.label == label)
                            .map(|slot| format!("{}#{}", slot.label, slot.id))
                            .collect(),
                    ),
                    Err(unanswered) => LastProbe::Unanswered(unanswered.to_string()),
                };
                *last_ref
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = probed;
                exactly_present(&answered.ok()?.loops, label, count).then_some(())
            },
        )
        .await
        {
            Ok(()) => return Ok(()),
            Err(stalled) => stalled,
        };
        Err(ClusterError::InstancesNotLive {
            node,
            label: label.to_owned(),
            wanted: count,
            last: last
                .into_inner()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            stalled,
        })
    }

    /// Answers once at least one instance of the loop `kind` lives on some running node and every instance of it
    /// on every running node sleeps on its wait: for a scenario that does not know which node ended the attempt
    /// whose retry timer a move must reach. An instance not yet announced is one a move would miss, and it does
    /// not exist before it is armed, so a scenario arms the timer (the call backing off) before it waits here.
    pub async fn until_instances_asleep_on_some_node(
        &self,
        kind: &str,
    ) -> Result<(), ClusterError> {
        let clock = self.clock.as_ref().ok_or(ClusterError::NoManualClock)?;
        until(
            "the instances of a node's loop asleep on their wait",
            GRACE,
            || async move {
                let mut live = 0;
                for node in &self.nodes {
                    if node.pid().is_none() {
                        continue;
                    }
                    let loops = clock
                        .answer_off_the_runtime(node.launch_token())
                        .await
                        .ok()?
                        .loops;
                    live += instances_all_asleep(&loops, kind)?;
                }
                (live > 0).then_some(())
            },
        )
        .await?;
        Ok(())
    }

    /// The count of the tally `name` of `node` now: the node is asked, and answers from what it counted after it
    /// read the ask, so a step that was finished before this call is in it.
    pub async fn tally(&self, node: usize, name: &str) -> Result<u64, ClusterError> {
        let clock = self.clock.as_ref().ok_or(ClusterError::NoManualClock)?;
        let answer = clock
            .answer_off_the_runtime(self.node(node).launch_token())
            .await?;
        Ok(answer.tallies.get(name).copied().unwrap_or(0))
    }

    /// Answers once the tally `name` of `node` reached `count`.
    pub async fn until_tally_at_least(
        &self,
        node: usize,
        name: &str,
        count: u64,
    ) -> Result<(), ClusterError> {
        let clock = self.clock.as_ref().ok_or(ClusterError::NoManualClock)?;
        let token = self.node(node).launch_token();
        Ok(
            until("a node's tally reaching its count", GRACE, || async move {
                tally_at_least(
                    &clock.answer_off_the_runtime(token).await.ok()?,
                    name,
                    count,
                )
                .then_some(())
            })
            .await?,
        )
    }

    /// Answers once the wake loop of `node` served or dropped every wake request a registration counted before this
    /// call. A registration counts its request before it queues it and queues it before it is answered, so a
    /// scenario that has seen its responder registered on `node` has a request counted, and the served and dropped
    /// cannot reach the count by a request that was queued first and counted after; a request counted after this
    /// call is not waited for. A request counted after this read and refused by a full queue counts as settled
    /// without having been served, so the guarantee holds while the queue of the node is not full.
    pub async fn until_wakes_served(&self, node: usize) -> Result<(), ClusterError> {
        let requested = self
            .tally(node, ostrel_core::armed_waits::WAKES_REQUESTED)
            .await?;
        let clock = self.clock.as_ref().ok_or(ClusterError::NoManualClock)?;
        let token = self.node(node).launch_token();
        Ok(until(
            "the wake loop of a node serving the requests counted",
            GRACE,
            || async move {
                wakes_settled(&clock.answer_off_the_runtime(token).await.ok()?, requested)
                    .then_some(())
            },
        )
        .await?)
    }

    /// The number of membership notifications of `op` that the waiters of `node` finished handling.
    pub async fn membership_handled(&self, node: usize, op: &str) -> Result<u64, ClusterError> {
        self.tally(node, &membership_handled_name(op)).await
    }

    /// Answers once the waiters of `node` finished handling `count` membership notifications of `op` in all.
    pub async fn until_membership_handled(
        &self,
        node: usize,
        op: &str,
        count: u64,
    ) -> Result<(), ClusterError> {
        self.until_tally_at_least(node, &membership_handled_name(op), count)
            .await
    }

    /// As [`Deployment::until_every_instance_asleep_after`] for the first move: every live instance sleeps.
    pub async fn until_every_instance_asleep(
        &self,
        node: usize,
        kind: &str,
    ) -> Result<BTreeMap<String, u64>, ClusterError> {
        self.until_every_instance_asleep_after(node, kind, &BTreeMap::new())
            .await
    }

    /// Moves the clock by `by` as [`Deployment::advance_clock`] does, once the heartbeat of the lease of every running
    /// node sleeps. The heartbeat renews the lease only when a move reaches it, so a move that lands while it is
    /// inside a renewal is one it misses: the lease then ends in the new time and the node is given up although it
    /// is alive. A scenario that moves the clock by the lease of a node and needs the nodes it did not kill to stay
    /// in the cluster moves it so.
    pub async fn advance_clock_past_a_node_lease(&self, by: Duration) -> Result<(), ClusterError> {
        self.until_every_node_asleep(ostrel_core::armed_waits::NODE_LEASE_HEARTBEAT_LABEL)
            .await?;
        self.advance_clock(by).await
    }

    /// How often a Session claims and a stream reads again a call that said to look again: the `poll_interval`
    /// the nodes were started with.
    pub fn poll_interval(&self) -> Duration {
        self.launch.timing.poll_interval
    }

    /// How often an open call stream carries a `Keepalive`.
    pub fn keepalive_interval(&self) -> Duration {
        self.launch.timing.invoke_keepalive_interval
    }

    /// Answers once the loop `label` of every running node sleeps on its wait, as [`Deployment::until_asleep`] says
    /// for one node.
    pub async fn until_every_node_asleep(&self, label: &str) -> Result<(), ClusterError> {
        let asleep: Vec<Option<u64>> = self
            .nodes
            .iter()
            .map(|node| node.pid().map(|_pid| 0))
            .collect();
        self.until_every_node_asleep_after(label, &asleep)
            .await
            .map(|_generations| ())
    }

    /// As [`Cluster::until_asleep_after`] for every running node; a node that exited is skipped, and so is a
    /// node that exits while it is waited for.
    async fn until_every_node_asleep_after(
        &self,
        label: &str,
        after: &[Option<u64>],
    ) -> Result<Vec<Option<u64>>, ClusterError> {
        let clock = self.clock.as_ref().ok_or(ClusterError::NoManualClock)?;
        let mut asleep = Vec::with_capacity(self.nodes.len());
        for (node, after) in self.nodes.iter().zip(after) {
            let Some(after) = after else {
                asleep.push(None);
                continue;
            };
            let token = node.launch_token();
            asleep.push(
                until("a node's loop asleep on its wait", GRACE, || async move {
                    if node.pid().is_none() {
                        return Some(None);
                    }
                    asleep_after(
                        &clock.answer_off_the_runtime(token).await.ok()?.loops,
                        label,
                        *after,
                    )
                    .map(Some)
                })
                .await?,
            );
        }
        Ok(asleep)
    }

    /// Moves the clock by `by` as [`Deployment::advance_clock`] does, once the reaper of `kind` of every running node
    /// sleeps: a reaper applies what a move brings due only when the move reaches it asleep, and a move that lands
    /// while it is inside a pass is one it misses.
    pub async fn advance_clock_once_reapers_sleep(
        &self,
        kind: ExpiryKind,
        by: Duration,
    ) -> Result<(), ClusterError> {
        self.until_every_node_asleep(&ostrel_core::armed_waits::reaper_label(kind).to_string())
            .await?;
        self.advance_clock(by).await
    }

    /// Moves the clock by the longest wait of a reaper of `kind` and answers once the reaper of every running
    /// node has passed, handled what it claimed and read the clock again: a reaper is moved while it sleeps,
    /// never while it is inside a pass, and a move that reaches it is the one its pass follows. Every pass
    /// claimed after this call, since the reaper was asleep at the first move. A pass that claims nothing
    /// because its claim failed or deferred an entry is not counted by the node and uses up its move: the clock
    /// is moved again once the reaper sleeps again. A cluster on the system clock passes on its own, and is
    /// waited for.
    pub async fn until_reapers_passed(&self, kind: ExpiryKind) -> Result<(), ClusterError> {
        let counted = ostrel_core::metrics::expiry_kind_label(kind);
        self.moving_until_passed(
            &ostrel_core::armed_waits::reaper_label(kind).to_string(),
            longest_reaper_wait(self.launch.timing.reaper_interval),
            |text| passes_over(text, counted),
        )
        .await
    }

    /// As [`Deployment::until_reapers_passed`] for the sweeper of the record family `kind`. The Backend expires its own records, so
    /// a sweeper waits ten intervals and time moves by the longest of them (12 s at the default interval).
    pub async fn until_sweeps_passed(&self, kind: SweepKind) -> Result<(), ClusterError> {
        let counted = ostrel_core::metrics::sweep_kind_label(kind);
        self.moving_until_passed(
            &ostrel_core::armed_waits::sweeper_label(kind).to_string(),
            longest_sweeper_wait(self.launch.timing.sweep_interval),
            |text| sweeps_over(text, counted),
        )
        .await
    }

    async fn moving_until_passed(
        &self,
        label: &str,
        wait: Duration,
        passes: impl Fn(&str) -> usize,
    ) -> Result<(), ClusterError> {
        if self.clock.is_none() {
            return self.until_passed_on_the_system_clock(&passes).await;
        }
        let mut asleep: Vec<Option<u64>> = self
            .nodes
            .iter()
            .map(|node| node.pid().map(|_pid| 0))
            .collect();
        asleep = self.until_every_node_asleep_after(label, &asleep).await?;
        let mut wanted = Vec::with_capacity(self.nodes.len());
        for (node, asleep) in self.nodes.iter().zip(&asleep) {
            wanted.push(match asleep {
                Some(_) => passes_of(node, &passes).await?.map(|passes| passes + 1),
                None => None,
            });
        }
        bounded("every node's loop passing", GRACE, async {
            loop {
                self.advance_clock(wait).await?;
                asleep = self.until_every_node_asleep_after(label, &asleep).await?;
                let mut all_passed = true;
                for (node, wanted) in self.nodes.iter().zip(&wanted) {
                    let Some(wanted) = wanted else { continue };
                    all_passed &= passes_of(node, &passes)
                        .await?
                        .is_none_or(|passes| passes >= *wanted);
                }
                if all_passed {
                    return Ok::<(), ClusterError>(());
                }
            }
        })
        .await?
    }

    async fn until_passed_on_the_system_clock(
        &self,
        passes: &impl Fn(&str) -> usize,
    ) -> Result<(), ClusterError> {
        for node in &self.nodes {
            let Some(base) = passes_of(node, passes).await? else {
                continue;
            };
            until("a node's loop passing", GRACE, || async {
                match passes_of(node, passes).await {
                    Ok(Some(passes)) => (passes >= base + 2).then_some(()),
                    Ok(None) | Err(_) => node.pid().is_none().then_some(()),
                }
            })
            .await?;
        }
        Ok(())
    }

    /// Starts one more node, and answers its index.
    pub async fn spawn_node(&mut self) -> Result<usize, ClusterError> {
        let node = Node::start(&self.launch, self.launch.backend_url.as_str()).await?;
        self.nodes.push(node);
        Ok(self.nodes.len() - 1)
    }

    /// Starts one more node on `ports` without adding it to the cluster, and says why it did not start. A node
    /// that exits while it starts is not started again.
    pub async fn try_node_on(&self, ports: Ports) -> Result<Node, StartError> {
        Node::start_on(&self.launch, self.launch.backend_url.as_str(), ports).await
    }

    /// Starts one more node whose data listener exposes only `labels`, so that it hides every op whose
    /// `expose` names none of them, and answers its index. The other nodes keep the listener the cluster
    /// was started with.
    pub async fn spawn_node_exposing(&mut self, labels: &[&str]) -> Result<usize, ClusterError> {
        let mut launch = self.launch.clone();
        launch.extra.listener_expose = labels.iter().map(|label| (*label).to_owned()).collect();
        let node = Node::start(&launch, self.launch.backend_url.as_str()).await?;
        self.nodes.push(node);
        Ok(self.nodes.len() - 1)
    }

    /// Starts one more node on `options`, which may differ from the options of the other nodes in the caps it
    /// reads at start, and answers its index. The other nodes, and the nodes started after, keep the options the
    /// cluster was started with. The options must name the same clients and signing keys as the cluster's, or the
    /// node refuses the tokens of the others.
    pub async fn spawn_node_with_options(
        &mut self,
        options: crate::config_options::ConfigOptions,
    ) -> Result<usize, ClusterError> {
        let mut launch = self.launch.clone();
        launch.extra.options = options;
        let node = Node::start(&launch, self.launch.backend_url.as_str()).await?;
        self.nodes.push(node);
        Ok(self.nodes.len() - 1)
    }

    /// Replaces the node at `index`, which was killed, by one started on the options of the cluster.
    pub async fn restart_killed_node(&mut self, index: usize) -> Result<(), ClusterError> {
        let node = self.nodes.get_mut(index).ok_or_else(|| {
            ClusterError::Io(std::io::Error::other(format!(
                "the cluster has no node {index}"
            )))
        })?;
        if node.pid().is_some() {
            return Err(ClusterError::Io(std::io::Error::other(format!(
                "node {index} is not killed, so it is not restarted"
            ))));
        }
        *node = Node::start(&self.launch, self.launch.backend_url.as_str()).await?;
        Ok(())
    }

    /// Replaces the node at `index` with one started on `signing_keys`, as a rolling restart onto a new key set
    /// does: the old node is asked to drain and must exit zero before the new one starts. Every node started
    /// from now on gets the same keys.
    pub async fn restart_node_with_keys(
        &mut self,
        index: usize,
        signing_keys: Vec<SigningKey>,
    ) -> Result<(), ClusterError> {
        let drain_timeout = self.launch.timing.drain_timeout;
        let node = self.nodes.get_mut(index).ok_or_else(|| {
            ClusterError::Io(std::io::Error::other(format!(
                "the cluster has no node {index}"
            )))
        })?;
        node.terminate()?;
        let exit = node.exited_within(drain_timeout + GRACE).await?;
        if exit.code() != Some(0) {
            return Err(ClusterError::Io(std::io::Error::other(format!(
                "the node drained and exited with {exit}"
            ))));
        }
        self.launch.extra.options.signing_keys = signing_keys;
        let started = Node::start(&self.launch, self.launch.backend_url.as_str()).await?;
        if let Some(slot) = self.nodes.get_mut(index) {
            *slot = started;
        }
        Ok(())
    }

    /// Replaces the node at `index`, which was asked to drain, by a new one on the same keys: the old node must
    /// exit zero within its drain timeout, and the new one is returned once it is ready.
    pub async fn replace_drained_node(&mut self, index: usize) -> Result<(), ClusterError> {
        let drain_timeout = self.launch.timing.drain_timeout;
        let node = self.nodes.get_mut(index).ok_or_else(|| {
            ClusterError::Io(std::io::Error::other(format!(
                "the cluster has no node {index}"
            )))
        })?;
        let exit = node.exited_within(drain_timeout + GRACE).await?;
        if exit.code() != Some(0) {
            return Err(ClusterError::Io(std::io::Error::other(format!(
                "the node drained and exited with {exit}"
            ))));
        }
        let started = Node::start(&self.launch, self.launch.backend_url.as_str()).await?;
        if let Some(slot) = self.nodes.get_mut(index) {
            *slot = started;
        }
        Ok(())
    }

    /// Runs the node's binary as an operator does with `arguments`, carrying `control_token` where the CLI reads
    /// it.
    pub async fn run_cli(
        &self,
        control_token: &str,
        arguments: &[&str],
    ) -> Result<CliRun, ClusterError> {
        let ran = Command::new(&self.launch.binary)
            .args(["--log-format", "text"])
            .args(arguments)
            .env(CONTROL_TOKEN_VAR, control_token)
            .stdin(Stdio::null())
            .output()
            .await?;
        Ok(CliRun {
            code: ran.status.code(),
            stdout: String::from_utf8_lossy(&ran.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&ran.stderr).into_owned(),
        })
    }

    /// The timing every node of the cluster was started with.
    pub fn timing(&self) -> Timing {
        self.launch.timing
    }

    /// The name of the cluster, which is the audience of its client tokens.
    pub fn cluster_name(&self) -> &str {
        &self.launch.cluster_name
    }

    /// The directory of the config files, which goes when the cluster does.
    pub fn dir(&self) -> &Path {
        &self.launch.dir
    }

    /// The node a scenario started at `index`.
    #[expect(
        clippy::indexing_slicing,
        reason = "a scenario names the nodes it started, and a wrong index is its own defect that stops that test"
    )]
    pub fn node(&self, index: usize) -> &Node {
        &self.nodes[index]
    }

    /// The address `node` serves its data Listener on.
    pub fn data_address(&self, node: usize) -> std::net::SocketAddr {
        std::net::SocketAddr::from(([127, 0, 0, 1], self.node(node).ports.data))
    }

    /// A client of `node`, authenticated as the cluster's registered client.
    pub async fn client(&self, node: usize) -> Result<Client, ClusterError> {
        self.client_of(&self.node(node).data_endpoint()).await
    }

    pub async fn client_of(&self, endpoint: &str) -> Result<Client, ClusterError> {
        self.client_of_as(endpoint, CLIENT_ID).await
    }

    /// A client of `node`, authenticated as the registered client `client`, by the secret its options gave.
    pub async fn client_as(&self, node: usize, client: &str) -> Result<Client, ClusterError> {
        self.client_of_as(&self.node(node).data_endpoint(), client)
            .await
    }

    /// A raw client of `node`, authenticated as the cluster's registered client.
    pub async fn raw_client(&self, node: usize) -> Result<RawClient, ClusterError> {
        self.raw_client_as(node, CLIENT_ID).await
    }

    /// A raw client of `node`, authenticated as the registered client `client`.
    pub async fn raw_client_as(
        &self,
        node: usize,
        client: &str,
    ) -> Result<RawClient, ClusterError> {
        let secret = self.secret_of(client)?;
        Ok(RawClient::connect(&self.node(node).data_endpoint(), client, &secret).await?)
    }

    fn secret_of(&self, client: &str) -> Result<String, ClusterError> {
        self.launch
            .extra
            .options
            .clients
            .iter()
            .find(|registered| registered.id == client)
            .and_then(|registered| registered.secret.clone())
            .ok_or_else(|| ClusterError::UnknownClient(client.to_owned()))
    }

    /// A client at `endpoint`, authenticated as the registered client `client`.
    pub async fn client_of_as(&self, endpoint: &str, client: &str) -> Result<Client, ClusterError> {
        let secret = ClientSecret::try_from(self.secret_of(client)?).map_err(io_error)?;
        let client_id: ClientId = client.parse().map_err(io_error)?;
        Self::connect(endpoint, Credentials::ClientSecret { client_id, secret }).await
    }

    /// A client of `node` that authenticates as `client` with an assertion of the federated issuer.
    pub async fn federated_client(
        &self,
        node: usize,
        client: &str,
    ) -> Result<Client, ClusterError> {
        let (Some(issuer), Some(federation)) = (
            &self.federated_issuer,
            &self.launch.extra.options.federation,
        ) else {
            return Err(ClusterError::UnknownClient(client.to_owned()));
        };
        let assertion =
            issuer.token_for(client, &federation.audience, Duration::from_secs(3600))?;
        let assertion_file = self.dir().join(format!("assertion-{client}.jwt"));
        std::fs::write(&assertion_file, assertion)?;
        let client_id: ClientId = client.parse().map_err(io_error)?;
        Self::connect(
            &self.node(node).data_endpoint(),
            Credentials::Federation {
                assertion_file,
                client_id: Some(client_id),
            },
        )
        .await
    }

    /// A client of the gateway at `endpoint`, such as a relay's, which asks `node` for its tokens, since a
    /// relay serves none.
    pub async fn client_through(
        &self,
        endpoint: &str,
        node: usize,
    ) -> Result<Client, ClusterError> {
        let secret = ClientSecret::try_from(self.secret_of(CLIENT_ID)?).map_err(io_error)?;
        let client_id: ClientId = CLIENT_ID.parse().map_err(io_error)?;
        let gateway: Endpoint = endpoint.parse().map_err(io_error)?;
        let tokens: Endpoint = self.node(node).data_endpoint().parse().map_err(io_error)?;
        Ok(Client::connect(
            &Config::new(gateway, Credentials::ClientSecret { client_id, secret })
                .with_token_endpoint(tokens.serving_tokens()),
        )
        .await?)
    }

    /// As [`Deployment::client_through`], whose channel awaits `hook` after each connection it dials and before the
    /// request that needed it is written: the hook can break a connection at the one moment no network gives on
    /// demand.
    pub async fn client_through_hooked(
        &self,
        endpoint: &str,
        node: usize,
        hook: AfterDial,
    ) -> Result<Client, ClusterError> {
        let secret = ClientSecret::try_from(self.secret_of(CLIENT_ID)?).map_err(io_error)?;
        let client_id: ClientId = CLIENT_ID.parse().map_err(io_error)?;
        let gateway: Endpoint = endpoint.parse().map_err(io_error)?;
        let tokens: Endpoint = self.node(node).data_endpoint().parse().map_err(io_error)?;
        Ok(Client::connect_with_hooks(
            &Config::new(gateway, Credentials::ClientSecret { client_id, secret })
                .with_token_endpoint(tokens.serving_tokens()),
            Time::runtime(),
            hook,
        )
        .await?)
    }

    async fn connect(endpoint: &str, credentials: Credentials) -> Result<Client, ClusterError> {
        let endpoint: Endpoint = endpoint.parse().map_err(io_error)?;
        Ok(Client::connect(&Config::new(endpoint, credentials)).await?)
    }

    /// Starts a responder process of the group `group` that reaches the cluster through `node`.
    pub fn responder(
        &self,
        node: usize,
        group: &str,
        capacity: u32,
    ) -> Result<ResponderProcess, ClusterError> {
        self.responder_at(&self.node(node).data_endpoint(), group, capacity)
    }

    /// Starts a responder process whose clock runs `ahead` of the clock the nodes read, so
    /// that it reads the deadline of every attempt it is given `ahead` earlier than the nodes do.
    pub fn responder_clock_ahead(
        &self,
        node: usize,
        group: &str,
        capacity: u32,
        ahead: Duration,
    ) -> Result<ResponderProcess, ClusterError> {
        let mut args =
            Self::responder_args(&self.node(node).data_endpoint(), group, capacity, false);
        args.clock_ahead_ms = i64::try_from(ahead.as_millis()).map_err(io_error)?;
        Ok(ResponderProcess::start(&self.responder_binary, &args)?)
    }

    /// Starts a responder process whose clock runs `behind` the clock the nodes read, so that it reads the
    /// deadline of every attempt it is given `behind` later than the nodes do.
    pub fn responder_clock_behind(
        &self,
        node: usize,
        group: &str,
        capacity: u32,
        behind: Duration,
    ) -> Result<ResponderProcess, ClusterError> {
        let mut args =
            Self::responder_args(&self.node(node).data_endpoint(), group, capacity, false);
        args.clock_ahead_ms = -i64::try_from(behind.as_millis()).map_err(io_error)?;
        Ok(ResponderProcess::start(&self.responder_binary, &args)?)
    }

    /// Starts a responder process that also serves the shipping contract, which the cluster must have pushed.
    pub fn shipping_responder(
        &self,
        node: usize,
        group: &str,
        capacity: u32,
    ) -> Result<ResponderProcess, ClusterError> {
        self.responder_with(&self.node(node).data_endpoint(), group, capacity, true)
    }

    /// Starts a responder process that also serves the broadcast contract, which the cluster must have pushed.
    pub fn broadcast_responder(
        &self,
        node: usize,
        group: &str,
        capacity: u32,
    ) -> Result<ResponderProcess, ClusterError> {
        let mut args =
            Self::responder_args(&self.node(node).data_endpoint(), group, capacity, false);
        args.broadcast = true;
        Ok(ResponderProcess::start(&self.responder_binary, &args)?)
    }

    /// Starts a responder process that also serves the `Notices` ops of the orders contract, which are Broadcasts.
    pub fn notices_responder(
        &self,
        node: usize,
        group: &str,
        capacity: u32,
    ) -> Result<ResponderProcess, ClusterError> {
        let mut args =
            Self::responder_args(&self.node(node).data_endpoint(), group, capacity, false);
        args.notices = true;
        Ok(ResponderProcess::start(&self.responder_binary, &args)?)
    }

    /// Starts a responder process that also serves the `Feed` streaming ops of the orders contract.
    pub fn feed_responder(
        &self,
        node: usize,
        group: &str,
        capacity: u32,
    ) -> Result<ResponderProcess, ClusterError> {
        let mut args =
            Self::responder_args(&self.node(node).data_endpoint(), group, capacity, false);
        args.feed = true;
        Ok(ResponderProcess::start(&self.responder_binary, &args)?)
    }

    /// Starts a responder process that reaches the cluster at `endpoint`, such as a proxy's.
    pub fn responder_at(
        &self,
        endpoint: &str,
        group: &str,
        capacity: u32,
    ) -> Result<ResponderProcess, ClusterError> {
        self.responder_with(endpoint, group, capacity, false)
    }

    /// Starts a responder process that reaches the gateway at `endpoint`, such as a relay's, and asks `node`
    /// for its tokens.
    pub fn responder_through(
        &self,
        endpoint: &str,
        node: usize,
        group: &str,
        capacity: u32,
    ) -> Result<ResponderProcess, ClusterError> {
        self.responder_via(endpoint, &self.node(node).data_endpoint(), group, capacity)
    }

    /// Starts a responder process that reaches the gateway at `endpoint` and asks the token endpoint of the
    /// server at `token_server` for its tokens, such as a proxy's a scenario cuts.
    pub fn responder_via(
        &self,
        endpoint: &str,
        token_server: &str,
        group: &str,
        capacity: u32,
    ) -> Result<ResponderProcess, ClusterError> {
        let mut args = Self::responder_args(endpoint, group, capacity, false);
        args.token_endpoint = Some(format!("{token_server}/oauth2/token"));
        Ok(ResponderProcess::start(&self.responder_binary, &args)?)
    }

    fn responder_with(
        &self,
        endpoint: &str,
        group: &str,
        capacity: u32,
        shipping: bool,
    ) -> Result<ResponderProcess, ClusterError> {
        Ok(ResponderProcess::start(
            &self.responder_binary,
            &Self::responder_args(endpoint, group, capacity, shipping),
        )?)
    }

    fn responder_args(endpoint: &str, group: &str, capacity: u32, shipping: bool) -> ResponderArgs {
        ResponderArgs {
            instance_label: None,
            endpoint: endpoint.to_owned(),
            client_id: CLIENT_ID.to_owned(),
            secret: CLIENT_SECRET.to_owned(),
            group: group.to_owned(),
            capacity,
            drain_timeout_ms: 3_000,
            shipping,
            broadcast: false,
            notices: false,
            feed: false,
            token_endpoint: None,
            clock_ahead_ms: 0,
            second_group: None,
            group_label_key: None,
        }
    }

    /// A control token of the cluster's admin.
    pub fn admin_token(&self) -> Result<String, ClusterError> {
        self.admin_token_valid_for(Duration::from_secs(3600))
    }

    /// A control token of the cluster's admin, issued at the time every running node has read, so that no node
    /// finds it issued in its future even while a move of the clock has not reached it yet, and valid for
    /// `lifetime` from the time the clock was moved to.
    pub fn admin_token_valid_for(&self, lifetime: Duration) -> Result<String, ClusterError> {
        let (issued_at, lifetime) = match self.clock {
            Some(_) => {
                let moved_to = seconds_of(self.clock_now()?)?;
                let read_by_every_node = seconds_of(self.clock_every_node_has_read()?)?;
                let unread = Duration::from_secs(moved_to.saturating_sub(read_by_every_node));
                (read_by_every_node, lifetime + unread)
            }
            None => (now_seconds()?, lifetime),
        };
        Ok(self
            .issuer
            .token_issued_at(ADMIN_SUBJECT, issued_at, lifetime)?)
    }

    /// The time of the clock that every running node has read: the start plus the least offset a node has
    /// acknowledged, none counting as no move. A node reads a move before it acknowledges it, so no node is
    /// behind this time.
    fn clock_every_node_has_read(&self) -> Result<Ts, ClusterError> {
        let clock = self.clock.as_ref().ok_or(ClusterError::NoManualClock)?;
        let moved_to = clock.offset()?;
        let read = self
            .nodes
            .iter()
            .filter(|node| node.pid().is_some())
            .map(|node| clock.acknowledged(node.launch_token()).unwrap_or_default())
            .fold(moved_to, Duration::min);
        let started = clock
            .started_at()
            .ok_or_else(|| ClockFileError::Io("the clock file records no start".to_owned()))?;
        let offset =
            i64::try_from(read.as_micros()).map_err(|_overflow| ClockFileError::Overflow)?;
        Ts::try_from(started.unix_micros() + offset)
            .map_err(|_before| ClusterError::Clock(ClockFileError::Overflow))
    }

    /// Pushes a contract through the control port of `node`, as `token` says, and answers what the port said.
    pub async fn push_with(
        &self,
        node: usize,
        token: Option<&str>,
        package: &str,
        descriptor_set: &[u8],
        force: bool,
    ) -> Result<ControlAnswer, ClusterError> {
        self.control(
            node,
            "contracts:push",
            token,
            package,
            descriptor_set,
            force,
        )
        .await
    }

    /// A request to the Admin API of `node` as the holder of `token`, answering what the control port said.
    pub async fn admin_request(
        &self,
        node: usize,
        method: reqwest::Method,
        path: &str,
        token: &str,
        body: Option<Value>,
    ) -> Result<ControlAnswer, ClusterError> {
        let mut request = self
            .http
            .request(
                method,
                format!("{}/api/v1{path}", self.node(node).control_url()),
            )
            .bearer_auth(token)
            .timeout(GRACE);
        if let Some(body) = body {
            request = request.json(&body);
        }
        let answer = request.send().await?;
        let status = answer.status().as_u16();
        let text = answer.text().await?;
        let body = serde_json::from_str(&text).unwrap_or(Value::String(text));
        Ok(ControlAnswer { status, body })
    }

    /// A read of the Admin API of `node` as the admin.
    pub async fn admin_get(&self, node: usize, path: &str) -> Result<ControlAnswer, ClusterError> {
        let token = self.admin_token()?;
        self.admin_request(node, reqwest::Method::GET, path, &token, None)
            .await
    }

    /// Pushes the orders contract as the admin.
    pub async fn push_orders(&self, node: usize) -> Result<ControlAnswer, ClusterError> {
        self.push(node, PACKAGE, DESCRIPTOR_SET).await
    }

    pub async fn push(
        &self,
        node: usize,
        package: &str,
        descriptor_set: &[u8],
    ) -> Result<ControlAnswer, ClusterError> {
        let token = self.admin_token()?;
        self.push_with(node, Some(&token), package, descriptor_set, false)
            .await
    }

    /// Checks a contract through the control port of `node`, which makes the node read the revisions the
    /// cluster holds.
    pub async fn check(
        &self,
        node: usize,
        package: &str,
        descriptor_set: &[u8],
    ) -> Result<ControlAnswer, ClusterError> {
        let token = self.admin_token()?;
        self.control(
            node,
            "contracts:check",
            Some(&token),
            package,
            descriptor_set,
            false,
        )
        .await
    }

    /// Checks a contract through the control port of `node` as the principal `token` names.
    pub async fn check_as(
        &self,
        node: usize,
        token: &str,
        package: &str,
        descriptor_set: &[u8],
    ) -> Result<ControlAnswer, ClusterError> {
        self.control(
            node,
            "contracts:check",
            Some(token),
            package,
            descriptor_set,
            false,
        )
        .await
    }

    /// Pushes through `node` and waits until every node serves the revision the push wrote: a node that was
    /// asked to check the same descriptor set has read the cluster's revisions.
    pub async fn push_everywhere(
        &self,
        node: usize,
        package: &str,
        descriptor_set: &[u8],
    ) -> Result<ControlAnswer, ClusterError> {
        let pushed = self.push(node, package, descriptor_set).await?;
        for index in 0..self.nodes.len() {
            self.check(index, package, descriptor_set).await?;
        }
        Ok(pushed)
    }

    async fn control(
        &self,
        node: usize,
        endpoint: &str,
        token: Option<&str>,
        package: &str,
        descriptor_set: &[u8],
        force: bool,
    ) -> Result<ControlAnswer, ClusterError> {
        let mut request = self
            .http
            .post(format!(
                "{}/api/v1/{endpoint}",
                self.node(node).control_url()
            ))
            .json(&json!({
                "package": package,
                "descriptor_set": BASE64.encode(descriptor_set),
                "force": force,
            }))
            .timeout(GRACE);
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        let answer = request.send().await?;
        let status = answer.status().as_u16();
        let text = answer.text().await?;
        let body = serde_json::from_str(&text).unwrap_or(Value::String(text));
        Ok(ControlAnswer { status, body })
    }

    /// Waits until a responder that already reported itself ready serves again through the nodes as they are now,
    /// as after a node died or restarted and the responder resumed or reopened its Session: the ready signal is
    /// spent once, so only the node's own view shows it. A call of an op nobody serves cannot tell it from a
    /// responder that has not registered yet: it asks the cheapest op until it is answered.
    pub async fn until_a_probe_is_answered(&self, client: &Client) -> Result<(), ClusterError> {
        let probe = billing::IssueRequest {
            order_id: "probe".to_owned(),
        }
        .encode_to_vec();
        let last = std::sync::Mutex::new(String::new());
        let served = until("a responder serving the contracts", GRACE * 3, || {
            let probe = probe.clone();
            let last = &last;
            async move {
                let call = Call::of(Invoices::ISSUE.parse().ok()?, probe);
                match client.call(call).await {
                    Completion::Response(_) => Some(()),
                    other @ (Completion::Declared(_) | Completion::Failed(_)) => {
                        *last
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner) =
                            format!("{other:?}");
                        None
                    }
                }
            }
        })
        .await;
        served.map_err(|stalled| {
            let last = last
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            ClusterError::Io(std::io::Error::other(format!(
                "{stalled}; the last probe ended {last}"
            )))
        })?;
        Ok(())
    }
}

/// What only a cluster on Redis can do: read the registrations and attempt leases it keeps.
impl Cluster {
    /// The Session of the one responder of `group` that serves `op` and whose Session no node has ended: read it
    /// while a single responder of the group serves `op`, before another that serves it starts, and hand it to
    /// [`Deployment::kill_responder`]. Several live Sessions are an error: the harness never guesses which one is
    /// a responder's.
    pub async fn session_serving(
        &self,
        op: &str,
        group: &str,
    ) -> Result<LiveSession, ClusterError> {
        self.session_serving_besides(op, group, &[]).await
    }

    /// Moves the clock past `lease_ttl`, so that the lease of whatever nobody renews ends, in two jumps of two
    /// thirds of it that wait for `registrations` registrations serving `op` to have renewed after each. A single
    /// jump past the lease also ends the lease of every registration that must survive: the Backend refuses its
    /// renewal and its responder binds it again in a new Session after a backoff that no scenario orders.
    ///
    /// `dead` names each killed responder whose attempt must lapse, with the call it ran: a [`Dead`] is made of
    /// the [`Ended`] that [`Deployment::kill_responder`] answers, so every one of them has had its Session ended at
    /// the node before the first jump. Before the second, the lease of each such attempt is read from the Backend
    /// and must be behind the clock the second jump reaches.
    pub async fn advance_clock_past_the_lease(
        &self,
        op: &str,
        registrations: usize,
        dead: &[Dead<'_>],
    ) -> Result<(), ClusterError> {
        self.advance_clock_past_the_lease_keeping(op, registrations, dead, &[])
            .await
    }

    /// Moves the clock by `by` as [`Deployment::advance_clock`] does and answers once `registrations` registrations
    /// serving `op` hold a lease that ends later than any lease held before the move could. A responder renews its lease by a heartbeat that runs
    /// on real time, so a scenario that moves the clock by more than a lease in all, between two heartbeats, finds
    /// the registration lapsed and the call it dispatches next ended `NO_RESPONDERS`.
    pub async fn advance_clock_renewing(
        &self,
        by: Duration,
        op: &str,
        registrations: usize,
    ) -> Result<(), ClusterError> {
        crate::lease_jump::within_the_lease(by, self.launch.timing.lease_ttl)?;
        let before = self.redis.registrations(op).await?;
        let floor = before
            .iter()
            .map(|registration| registration.expires_at)
            .max()
            .unwrap_or_default()
            .saturating_add(u64::try_from(by.as_micros()).unwrap_or(u64::MAX));
        self.advance_clock(by).await?;
        let seen = std::sync::Mutex::new(String::new());
        let waited = until("registrations renewing their lease", GRACE, || async {
            let listed = self.redis.registrations(op).await.ok()?;
            *seen
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = format!("{listed:?}");
            renewed(&listed, floor, registrations).then_some(())
        })
        .await;
        waited.map_err(|stalled| {
            let seen = seen
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            ClusterError::Io(std::io::Error::other(format!(
                "{stalled}; the Backend lists the registrations {seen} for {op}, and {registrations} were to end at {floor} or later"
            )))
        })
    }

    /// As [`Cluster::session_serving`], for a responder started after those whose Sessions are `known`.
    pub async fn session_serving_besides(
        &self,
        op: &str,
        group: &str,
        known: &[&LiveSession],
    ) -> Result<LiveSession, ClusterError> {
        let registered = self
            .redis
            .registered_sessions_of(op, |registered_group| registered_group == group)
            .await?;
        let mut ended = self.ended_sessions();
        ended.extend(known.iter().map(|session| session.as_str().to_owned()));
        the_one_live_session(&registered, &ended).map_err(|live| ClusterError::SessionNotTold {
            op: op.to_owned(),
            group: group.to_owned(),
            live,
        })
    }

    /// As [`Cluster::advance_clock_past_the_lease`] for a scenario whose responders that serve `op` also run the
    /// attempts `surviving`. A heartbeat renews the registrations and then rebinds the leases of the attempts it
    /// reports, so the wait after each jump also reads each survivor's attempt lease in the Backend and goes on
    /// once it ends at [`crate::session_fence::rebind_floor`] or later: the clock before the jump, the step and
    /// the lease ttl, an end that only a rebind made after the jump reaches.
    ///
    /// When attempts are `dead`, the second jump also waits for the attempt lease reaper of every node to sleep
    /// again: the pass the first jump woke may still be inside its claim, and a sleep it creates after the second
    /// jump is one that no move wakes.
    pub async fn advance_clock_past_the_lease_keeping(
        &self,
        op: &str,
        registrations: usize,
        dead: &[Dead<'_>],
        surviving: &[Surviving<'_>],
    ) -> Result<(), ClusterError> {
        let step = self.launch.timing.lease_ttl / 3 * 2;
        let before = self.redis.registered_sessions(op).await?;
        self.jump_and_wait_for_the_survivors(step, op, registrations, surviving)
            .await?;
        self.lapsing(dead, step).await?;
        if !dead.is_empty() {
            self.until_every_node_asleep(
                &ostrel_core::armed_waits::reaper_label(ExpiryKind::AttemptLease).to_string(),
            )
            .await?;
        }
        self.jump_and_wait_for_the_survivors(step, op, registrations, surviving)
            .await?;
        let after = self.redis.registered_sessions(op).await?;
        let new = crate::registration_credits::new_sessions(&before, &after);
        if new.is_empty() {
            Ok(())
        } else {
            Err(ClusterError::RegistrationsLapsed {
                op: op.to_owned(),
                new,
            })
        }
    }

    async fn jump_and_wait_for_the_survivors(
        &self,
        step: Duration,
        op: &str,
        registrations: usize,
        surviving: &[Surviving<'_>],
    ) -> Result<(), ClusterError> {
        let step_micros = u64::try_from(step.as_micros()).unwrap_or(u64::MAX);
        let lease_ttl_micros =
            u64::try_from(self.launch.timing.lease_ttl.as_micros()).unwrap_or(u64::MAX);
        let floor = crate::session_fence::rebind_floor(
            self.backend_micros()?,
            step_micros,
            lease_ttl_micros,
        );
        self.advance_clock_renewing(step, op, registrations).await?;
        for survivor in surviving {
            let seen = std::sync::Mutex::new(Vec::new());
            let waited = until("a surviving attempt's lease rebound", GRACE, || async {
                let ends = self.redis.attempt_lease_ends(survivor.call_id).await.ok()?;
                let rebound = crate::session_fence::rebound(&ends, floor, survivor.attempts);
                *seen
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = ends;
                rebound.then_some(())
            })
            .await;
            if waited.is_err() {
                let ends = seen
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .clone();
                return Err(ClusterError::SurvivorNotRebound {
                    call_id: survivor.call_id.to_owned(),
                    ends,
                    wanted: survivor.attempts,
                    floor,
                });
            }
        }
        Ok(())
    }

    async fn lapsing(&self, dead: &[Dead<'_>], step: Duration) -> Result<(), ClusterError> {
        let reached = self
            .backend_micros()?
            .saturating_add(u64::try_from(step.as_micros()).unwrap_or(u64::MAX));
        for attempt in dead {
            let ends = self.redis.attempt_lease_ends(attempt.call_id).await?;
            if let Some(end) = ends.into_iter().find(|end| *end > reached) {
                return Err(ClusterError::DeadAttemptRenewed {
                    call_id: attempt.call_id.to_owned(),
                    end,
                    reached,
                });
            }
        }
        Ok(())
    }

    /// Waits until `registrations` registrations serving `op` are listed in the Backend with a lease that is live
    /// by its clock, and one of them advertises a credit. A responder that served a call advertises the credits it held at its last heartbeat, which is
    /// zero when that heartbeat followed its claim and not yet the grant that gives the credit back, and a
    /// dispatch of a call that asked for no wait ends `OVERLOADED` against that zero. No caller can tell the two states apart, so a
    /// scenario that depends on a responder of one credit waits here after the call that used it and before the
    /// next dispatch, and one that starts another responder waits until it is listed too.
    pub async fn until_credits_advertised(
        &self,
        op: &str,
        registrations: usize,
    ) -> Result<(), ClusterError> {
        let seen = std::sync::Mutex::new(String::new());
        let advertised = until("registrations advertising a credit", GRACE, || async {
            let listed = self.redis.registrations(op).await;
            let now = self.backend_micros().ok()?;
            *seen
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) =
                format!("{listed:?} at {now}");
            served(&listed.ok()?, registrations, now).then_some(())
        })
        .await;
        advertised.map_err(|stalled| {
            let seen = seen
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            ClusterError::Io(std::io::Error::other(format!(
                "{stalled}; the Backend lists the registrations {seen} for {op}, and {registrations} live registrations were to be listed, one advertising a credit"
            )))
        })
    }

    /// Waits until `node` said, after the lines `since` counts, that the claims of every registration of `op`
    /// settled with `unpromised` credits held by its seat, and answers the lines it said, which the next wait
    /// starts from. A registration claims only when asked, and holds `unpromised` credits only once its
    /// responder granted back every credit an ended attempt freed: from that line on no claim of it is in flight
    /// or owed, and its seat holds every credit, until a call takes one. Needs
    /// [`ClusterOptions::claiming_only_when_asked`].
    pub async fn until_claims_settled(
        &self,
        node: usize,
        op: &str,
        unpromised: u32,
        since: &ClaimsSettled,
    ) -> Result<ClaimsSettled, ClusterError> {
        let mut settled = BTreeMap::new();
        for reg_id in self.redis.registered_ids(op).await? {
            let before = since.0.get(&reg_id).copied().unwrap_or(0);
            let logs = &self.node(node).logs;
            let said = until("the claims of a registration settling", GRACE, || async {
                let said = settled_lines(&logs.lines(), &reg_id);
                said.iter()
                    .skip(before)
                    .any(|held| *held == Some(u64::from(unpromised)))
                    .then_some(said.len())
            })
            .await
            .map_err(|stalled| {
                let said = settled_lines(&logs.lines(), &reg_id);
                ClusterError::Io(std::io::Error::other(format!(
                    "{stalled}; registration {reg_id} of {op} on node {node} settled with {said:?} credits held, the first {before} of them before, and was to settle with {unpromised}"
                )))
            })?;
            settled.insert(reg_id, said);
        }
        Ok(ClaimsSettled(settled))
    }

    /// Waits until a responder that already reported itself ready serves again through the nodes as they are now,
    /// as after a node died or restarted and the responder resumed or reopened its Session: the ready signal is
    /// spent once, so only the node's own view shows it. A call of an op nobody serves cannot tell it from a
    /// responder that has not registered yet: it asks the cheapest op until it is answered, and then
    /// until the Backend lists a credit for the op again, as [`Cluster::until_credits_advertised`] says.
    pub async fn until_serving(&self, client: &Client) -> Result<(), ClusterError> {
        self.until_a_probe_is_answered(client).await?;
        self.until_credits_advertised(Invoices::ISSUE, 1).await
    }
}

impl Drop for Deployment {
    fn drop(&mut self) {
        drop(std::fs::remove_dir_all(&self.launch.dir));
    }
}

fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn seconds_of(time: Ts) -> Result<u64, ClusterError> {
    u64::try_from(time.unix_micros() / 1_000_000)
        .map_err(|_before| ClusterError::Clock(ClockFileError::Overflow))
}

fn io_error(error: impl std::fmt::Display) -> ClusterError {
    ClusterError::Io(std::io::Error::other(error.to_string()))
}

/// Runs `ostrel migrate` against the cluster's Backend.
async fn migrate(launch: &Launch) -> Result<(), ClusterError> {
    let config = NodeConfig {
        cluster_name: launch.cluster_name.clone(),
        ports: Ports::ANY,
        timing: launch.timing,
        control_issuer: launch.control_issuer.clone(),
        control_jwks_uri: launch.control_jwks_uri.clone(),
        extra: launch.extra.clone(),
    };
    let path = launch.dir.join("migrate.yaml");
    std::fs::write(&path, config.render()).map_err(ClusterError::Directory)?;
    let mut migrating = Command::new(&launch.binary);
    migrating
        .arg("--config")
        .arg(&path)
        .arg("migrate")
        .envs(launch.extra.backend.environment(&launch.backend_url))
        .envs(launch.extra.more_shards_environment())
        .env(SIGNING_KEYS_VAR, launch.extra.options.signing_keys_json());
    if launch.extra.options.manual_clock {
        migrating
            .env(CLOCK_FILE_VAR, launch.dir.join(CLOCK_FILE_NAME))
            .env(CLOCK_TOKEN_VAR, uuid::Uuid::now_v7().to_string());
    }
    let ran = migrating.stdin(Stdio::null()).output().await?;
    if ran.status.success() {
        Ok(())
    } else {
        Err(ClusterError::Migrate(format!(
            "{}: {}",
            ran.status,
            String::from_utf8_lossy(&ran.stderr)
        )))
    }
}

/// Starts `count` nodes at once, which answer in the order they became ready.
async fn started_together(
    launch: &Launch,
    backend_url: &str,
    count: usize,
) -> Result<Vec<Node>, ClusterError> {
    let mut starting = tokio::task::JoinSet::new();
    for _node in 0..count {
        let launch = launch.clone();
        let backend_url = backend_url.to_owned();
        starting.spawn(async move { Node::start(&launch, &backend_url).await });
    }
    let mut nodes = Vec::with_capacity(count);
    while let Some(joined) = starting.join_next().await {
        let node = joined
            .map_err(|failed| ClusterError::Io(std::io::Error::other(failed.to_string())))??;
        nodes.push(node);
    }
    Ok(nodes)
}

/// How many passes `node` has made, by `passes` over its metrics; none for a node that exited.
async fn passes_of(
    node: &Node,
    passes: &impl Fn(&str) -> usize,
) -> Result<Option<usize>, ClusterError> {
    match node.metrics().await {
        Ok(text) => Ok(Some(passes(&text))),
        Err(_unreachable) if node.pid().is_none() => Ok(None),
        Err(unreachable) => Err(ClusterError::from(unreachable)),
    }
}

fn membership_handled_name(op: &str) -> String {
    ostrel_core::armed_waits::instance_label(ostrel_core::armed_waits::MEMBERSHIP_HANDLED_KIND, &op)
}
