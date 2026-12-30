//! What a benchmark runs on: one node over a Backend, a caller of it, and a way to start Responders.

use std::error::Error;
use std::path::PathBuf;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use ostrel_bench::command_stats::CommandStats;
use ostrel_bench::decomposition::{ThreadStat, parse_redis_cpu, section_of};
use ostrel_bench::postgres::{Durability, PostgresRig, Route, SERVER_CONFIG};
use ostrel_bench::selection::{IN_PROCESS, runs_in_process};
use ostrel_bench::valkey_reading::Reading;
use ostrel_contract_fixtures::{billing_contract, example_contract};
use ostrel_e2e::cluster::{Cluster, ClusterOptions, Deployment, Migration};
use ostrel_e2e::config_options::{ConfigOptions, RetrySpec};
use ostrel_e2e::dev_node::DevNode;
use ostrel_e2e::node_config::Extra;
use ostrel_e2e::postgres::{PostgresCluster, PostgresStack, ServerSettings};
use ostrel_e2e::raw_client::RawClient;
use ostrel_e2e::redis::Limits;
use ostrel_e2e::responder_args::ResponderArgs;
use ostrel_e2e::responder_process::ResponderProcess;
use ostrel_e2e::wait::GRACE;
use ostrel_sdk::{Client, ClientId, ClientSecret, Config, Credentials, Endpoint};
use serde_json::json;

use ostrel_bench::affinity;
use ostrel_bench::args::Options;

pub(crate) type BenchError = Box<dyn Error + Send + Sync>;

/// The Redis the benchmarks run against: the size of a small managed instance.
pub(crate) const REDIS_LIMITS: Limits = Limits {
    cpus: 2,
    memory_bytes: 3 * 1024 * 1024 * 1024,
};

/// The size of one shard server: the baseline's Redis, or the vCPUs a run that cannot give every shard the baseline's
/// size says, with the memory the baseline has.
pub(crate) fn shard_limits(vcpus: Option<u32>) -> Limits {
    Limits {
        cpus: vcpus.unwrap_or(REDIS_LIMITS.cpus),
        ..REDIS_LIMITS
    }
}

/// The Postgres the benchmarks run against: the same size as the Redis.
pub(crate) const POSTGRES_LIMITS: Limits = REDIS_LIMITS;

/// The HTTP Listener of the `http` benchmark.
const HTTP_LISTENER: &str = "  - name: bench-web\n    kind: http\n    bind: 127.0.0.1:0\n    require_client_auth: true\n    http:\n      max_sync_wait: 30s";

const BILLING_PACKAGE: &str = "acme.billing.v1";

/// The Backend a node of a rig keeps its state in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Backend {
    Redis,
    Memory,
    Postgres(PostgresRig),
}

impl Backend {
    /// The label of the rows of this Backend: Postgres rows name the route and the commit they ran with.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Redis => "redis",
            Self::Memory => "memory",
            Self::Postgres(PostgresRig {
                route: Route::Direct,
                durability: Durability::Durable,
            }) => "postgres",
            Self::Postgres(PostgresRig {
                route: Route::Direct,
                durability: Durability::Asynchronous,
            }) => "postgres-async",
            Self::Postgres(PostgresRig {
                route: Route::PgBouncer,
                durability: Durability::Durable,
            }) => "postgres-pgbouncer",
            Self::Postgres(PostgresRig {
                route: Route::PgBouncer,
                durability: Durability::Asynchronous,
            }) => "postgres-pgbouncer-async",
        }
    }
}

impl Backend {
    /// The Backend a benchmark measures when asked for on `self`: the benchmarks that call the Backend port in
    /// process go straight to the server, so that a row behind a pooler is measured without it and labelled so.
    pub(crate) fn measured_by(self, benchmark: &str) -> Self {
        match self {
            Self::Postgres(rig) if runs_in_process(benchmark) => Self::Postgres(PostgresRig {
                route: Route::Direct,
                ..rig
            }),
            Self::Postgres(_) | Self::Redis | Self::Memory => self,
        }
    }
}

enum Node {
    Cluster(Box<Cluster>),
    Postgres(Box<PostgresCluster>),
    Dev(Box<DevNode>),
}

impl Node {
    /// The nodes of a cluster, whichever Backend they share; a dev node is no cluster.
    fn deployment(&self) -> Option<&Deployment> {
        match self {
            Self::Cluster(cluster) => Some(cluster),
            Self::Postgres(cluster) => Some(cluster),
            Self::Dev(_) => None,
        }
    }

    fn deployment_mut(&mut self) -> Option<&mut Deployment> {
        match self {
            Self::Cluster(cluster) => Some(cluster),
            Self::Postgres(cluster) => Some(cluster),
            Self::Dev(_) => None,
        }
    }
}

/// What a benchmark asks of the node it runs on. A node on Redis or Postgres takes all of it; a dev node on the memory
/// Backend takes none of it from the harness.
#[derive(Default)]
pub(crate) struct Settings {
    pub(crate) retry: Option<RetrySpec>,
    /// The timeout of every op, which is also the longest a caller can give a call.
    pub(crate) op_timeout: Option<std::time::Duration>,
    /// The file the node writes its profile to when it ends, for a node built to profile.
    pub(crate) profile: Option<PathBuf>,
    /// A second Listener of the node, over HTTP, which takes client tokens. Only a node of a cluster has one.
    pub(crate) http: bool,
    /// How many connections the benchmark holds open on the node at most, so that the data listener takes them all
    /// where the listener's default would stop at 10 000.
    pub(crate) connections: Option<usize>,
}

/// The connections the data listener takes beyond the ones a benchmark holds: the Responders' and the harness's own.
const CONNECTIONS_BEYOND_THE_HELD: usize = 1_000;

/// How long a node is given to drain and write its profile.
const STOP_BOUND: std::time::Duration = std::time::Duration::from_secs(120);

/// The CPUs of a node: as many as the vCPUs of the Redis it runs against.
pub(crate) const NODE_CPUS: usize = 2;

/// What a benchmark runs on, wherever the nodes are: a caller of them, the Responders that serve the calls, and what the
/// nodes and their Backend say of themselves. A reading the rig cannot take answers `None`, and a benchmark then
/// says it was not read.
pub(crate) trait Rig {
    /// A caller of the node, on a connection of its own.
    fn client(&self) -> &Client;

    /// A caller of each node, in node order: a rig of one node has one.
    fn clients(&self) -> &[Client] {
        std::slice::from_ref(self.client())
    }

    /// The caller the `number`th call goes through, the calls going round the nodes in turn.
    fn client_for(&self, number: usize) -> &Client {
        let clients = self.clients();
        clients
            .get(number.checked_rem(clients.len()).unwrap_or(0))
            .unwrap_or_else(|| self.client())
    }

    /// The data endpoint of a node and an access token for it, fetched once: the connections of the connections
    /// benchmark present it, so that none of them asks the token endpoint for another.
    async fn endpoint_and_token(&self) -> Result<(String, String), BenchError>;

    /// The base URL of the HTTP Listener and a client token.
    async fn http_endpoint_and_token(&self) -> Result<(String, String), BenchError>;

    /// `count` callers of the node, each on a connection of its own.
    async fn callers(&self, count: usize) -> Result<Vec<Client>, BenchError>;

    /// What the Backend has used and run so far, for a rig that reads its `INFO`: a row's window is the difference of
    /// two of these. A Backend that cannot be read fails, and never reads as a zero.
    async fn backend_reading(&self) -> Result<Option<Reading>, BenchError> {
        Ok(None)
    }

    /// What the Postgres has counted and its container used so far, for a rig that started the server and so can ask
    /// it and its container: a window's difference of two readings is told beside its row. A rig that did not start
    /// the server, such as the remote rig on a managed one, answers `None`.
    async fn postgres_reading(
        &self,
    ) -> Result<Option<ostrel_bench::postgres_reading::Reading>, BenchError> {
        Ok(None)
    }

    /// What the Postgres has counted of each function of the Backend so far, for a rig that started the server.
    async fn postgres_functions(
        &self,
    ) -> Result<Option<ostrel_bench::postgres_functions::FunctionsReading>, BenchError> {
        Ok(None)
    }

    /// What the container of the Postgres may use by its cgroup, for a rig that started it.
    async fn postgres_limits(&self) -> Result<Option<String>, BenchError> {
        Ok(None)
    }

    /// As [`Rig::redis_info`], of every shard server in shard order: a rig of one has one.
    async fn redis_infos(&self, section: &str) -> Result<Vec<String>, BenchError> {
        Ok(self.redis_info(section).await?.into_iter().collect())
    }

    /// The CPU, in microseconds, each shard server's process has used so far, for a rig that can read them; none
    /// for one that cannot.
    async fn shard_cpu_micros(&self) -> Result<Vec<u64>, BenchError> {
        Ok(Vec::new())
    }

    /// What the Backend may use by its cgroup, for a rig that can read it.
    async fn redis_limits(&self) -> Result<Option<String>, BenchError>;

    /// A section of the `INFO` report of the Backend, for a rig that can read it.
    async fn redis_info(&self, section: &str) -> Result<Option<String>, BenchError>;

    /// The text of a node's `/metrics`, for a rig that has a node to ask.
    async fn node_metrics(&self) -> Result<Option<String>, BenchError>;

    /// The command counters of the Backend, for a rig that can read them.
    async fn redis_command_stats(&self) -> Result<Option<CommandStats>, BenchError>;

    /// A Responder of `group` that serves every op the benchmarks call, ready once the node holds its registrations.
    async fn responder(&self, group: &str, capacity: u32) -> Result<ResponderProcess, BenchError>;

    /// As [`Rig::responder`], serving the `Feed` ops of the streaming benchmarks too.
    async fn feed_responder(
        &self,
        group: &str,
        capacity: u32,
    ) -> Result<ResponderProcess, BenchError>;

    /// How many entries the channel `direction` of the call `call_id` holds in the Backend now.
    async fn stream_entries(
        &self,
        call_id: &str,
        direction: &str,
    ) -> Result<Option<u64>, BenchError>;

    /// A field of the hash of the call `call_id` in the Backend.
    async fn call_field(&self, call_id: &str, field: &str) -> Result<Option<String>, BenchError>;

    /// The process of the node, for a rig that started it and so can read it.
    fn process(&self) -> Result<Option<NodeProcess>, BenchError>;
}

/// The process of a node this harness started, and the readings of it that `/proc` gives. Only a rig that started
/// the node can make one: [`NodeProcess::of`] is private to this module.
#[derive(Debug, Clone, Copy)]
pub(crate) struct NodeProcess {
    pid: u32,
}

impl NodeProcess {
    fn of(pid: u32) -> Self {
        Self { pid }
    }

    /// The CPU ticks, user and system together, the node's process has used.
    pub(crate) fn cpu_ticks(self) -> Result<u64, BenchError> {
        let stat = ThreadStat::parse(&std::fs::read_to_string(format!(
            "/proc/{}/stat",
            self.pid
        ))?)?;
        Ok(stat.ticks.user + stat.ticks.system)
    }

    /// The resident memory of the node now.
    pub(crate) fn resident_bytes(self) -> Result<u64, BenchError> {
        let status = std::fs::read_to_string(format!("/proc/{}/status", self.pid))?;
        Ok(ostrel_bench::connections::resident_bytes_of_status(
            &status,
        )?)
    }
}

pub(crate) struct LocalRig {
    node: Node,
    node_cpus: Vec<usize>,
    client: Client,
    responder_binary: PathBuf,
}

impl LocalRig {
    /// One node on `backend` with the orders and billing contracts pushed, set up as `settings` says, which only a
    /// node of a cluster can be told.
    pub(crate) async fn start(
        backend: Backend,
        options: &Options,
        settings: Settings,
        node_cpus: &[usize],
    ) -> Result<Self, BenchError> {
        let rig = Box::pin(Self::start_unlimited(backend, options, settings, node_cpus)).await?;
        rig.limit_node()?;
        Ok(rig)
    }

    /// The process id of the node.
    /// The engine line of the Backend the rig started, for a rig on Redis.
    pub(crate) async fn engine_line(&self) -> Result<Option<String>, BenchError> {
        match &self.node {
            Node::Cluster(cluster) => Ok(Some(engine_line_of(&cluster.redis).await?)),
            Node::Postgres(_) | Node::Dev(_) => Ok(None),
        }
    }

    /// What each shard server after the first may use by its cgroup, in shard order, for a rig on Redis.
    pub(crate) async fn more_shard_limit_lines(&self) -> Result<Vec<String>, BenchError> {
        let mut lines = Vec::new();
        if let Node::Cluster(cluster) = &self.node {
            for shard in &cluster.more_shards {
                lines.push(shard.cgroup_limits().await?);
            }
        }
        Ok(lines)
    }

    pub(crate) fn node_pid(&self) -> Result<u32, BenchError> {
        let pid = match (&self.node, self.node.deployment()) {
            (_node, Some(deployment)) => deployment.node(0).pid(),
            (Node::Dev(dev), None) => dev.pid(),
            (_node, None) => None,
        };
        pid.ok_or_else(|| "the node has exited: its limit cannot be confirmed".into())
    }

    /// Asks the node to drain and waits for it to exit by itself, which is when a node built to profile writes its
    /// profile; a node that does not exit successfully within [`STOP_BOUND`] is an error.
    pub(crate) async fn stop(&mut self) -> Result<(), BenchError> {
        let status = match &mut self.node {
            Node::Dev(dev) => {
                dev.terminate()?;
                dev.exited_within(STOP_BOUND).await?
            }
            clustered @ (Node::Cluster(_) | Node::Postgres(_)) => {
                let node = clustered
                    .deployment_mut()
                    .and_then(|deployment| deployment.nodes.first_mut())
                    .ok_or("the cluster has no node to stop")?;
                node.terminate()?;
                node.exited_within(STOP_BOUND).await?
            }
        };
        if status.success() {
            Ok(())
        } else {
            Err(format!("the node ended with {status} when asked to drain").into())
        }
    }

    /// Limits every thread of the node to its CPUs and reads the limit back from the running process.
    fn limit_node(&self) -> Result<(), BenchError> {
        let pid = self.node_pid()?;
        affinity::pin(pid, &self.node_cpus)?;
        self.confirm_limit()
    }

    /// Reads the limit of the node back from the running process: no number is printed for a node whose limit is
    /// not what was applied.
    pub(crate) fn confirm_limit(&self) -> Result<(), BenchError> {
        Ok(affinity::confirm(self.node_pid()?, &self.node_cpus)?)
    }

    async fn start_unlimited(
        backend: Backend,
        options: &Options,
        settings: Settings,
        node_cpus: &[usize],
    ) -> Result<Self, BenchError> {
        let node_cpus = node_cpus.to_vec();
        match backend {
            Backend::Redis => {
                let cluster = Cluster::start_sharded(
                    cluster_options_of(options, backend, &settings),
                    Some(shard_limits(options.shard_vcpus)),
                    usize::from(options.shards),
                )
                .await?;
                push_contracts(&cluster).await?;
                let client = cluster.client(0).await?;
                Ok(Self {
                    node: Node::Cluster(Box::new(cluster)),
                    node_cpus,
                    client,
                    responder_binary: options.responder_binary.clone(),
                })
            }
            Backend::Postgres(rig) => {
                let stack = PostgresStack::start_with(
                    match rig.route {
                        Route::Direct => ostrel_e2e::postgres::Route::Direct,
                        Route::PgBouncer => ostrel_e2e::postgres::Route::PgBouncer,
                    },
                    ServerSettings {
                        limits: Some(POSTGRES_LIMITS),
                        config: Some(SERVER_CONFIG.to_owned()),
                        durability: rig.durability,
                    },
                )
                .await?;
                let section = stack.section();
                let cluster = PostgresCluster::start_on(
                    &stack,
                    section,
                    cluster_options_of(options, backend, &settings),
                    Migration::Run,
                )
                .await?;
                push_contracts(&cluster).await?;
                let client = cluster.client(0).await?;
                Ok(Self {
                    node: Node::Postgres(Box::new(cluster)),
                    node_cpus,
                    client,
                    responder_binary: options.responder_binary.clone(),
                })
            }
            Backend::Memory => {
                if settings.retry.is_some() {
                    return Err(
                        "a node on the memory Backend takes no retry policy of its own".into(),
                    );
                }
                if options.backend_latency_ms.is_some() {
                    return Err(
                        "a node on the memory Backend has no link to Redis or Postgres to put a latency on"
                            .into(),
                    );
                }
                if options.group_limit.is_some() {
                    return Err(
                        "a node on the memory Backend takes no group limit of its own".into(),
                    );
                }
                let dev = DevNode::start_profiled(
                    &options.node_binary,
                    settings.op_timeout,
                    settings.profile.as_deref(),
                )
                .await?;
                let http = reqwest::Client::new();
                for (package, descriptor_set) in contracts() {
                    let pushed = http
                        .post(format!("{}/api/v1/contracts:push", dev.control_url()))
                        .bearer_auth("any-token-at-all")
                        .json(&json!({
                            "package": package,
                            "descriptor_set": BASE64.encode(descriptor_set),
                            "force": false,
                        }))
                        .send()
                        .await?;
                    if pushed.status().as_u16() != 200 {
                        return Err(format!("{package} was refused: {}", pushed.status()).into());
                    }
                }
                let client = dev_client(&dev).await?;
                Ok(Self {
                    node: Node::Dev(Box::new(dev)),
                    node_cpus,
                    client,
                    responder_binary: options.responder_binary.clone(),
                })
            }
        }
    }
}

/// The line that tells a row behind a pooler that its in-process benchmarks bypass the pooler, and by which label
/// their rows are known: none for a row that is not behind a pooler.
pub(crate) fn in_process_note(backend: Backend) -> Option<String> {
    let measured = backend.measured_by("claim");
    (measured != backend).then(|| {
        format!(
            "[{}] the in-process benchmarks ({}) call the Backend port straight at the server and bypass the pooler: their rows are labelled [{}]",
            backend.name(),
            IN_PROCESS.join(", "),
            measured.name()
        )
    })
}

/// How often the nodes of a row behind a pooler poll when `--poll-ms` does not say: the node's own default, which
/// is the first of the two intervals the record measures.
const POOLED_POLL_MS: u64 = 1_000;

/// Whether the nodes of `backend` reach it through a pooler, which is the one place a row polls at the default of
/// [`POOLED_POLL_MS`].
fn behind_a_pooler(backend: Backend) -> bool {
    matches!(
        backend,
        Backend::Postgres(PostgresRig {
            route: Route::PgBouncer,
            ..
        })
    )
}

/// The poll interval of the nodes on `backend` in milliseconds and what says it: `--poll-ms`, else the default of a
/// row behind a pooler; none leaves the nodes on the harness's own.
fn poll_of(backend: Backend, options: &Options) -> Option<(u64, &'static str)> {
    match options.poll_ms {
        Some(poll) => Some((poll, "--poll-ms")),
        None => behind_a_pooler(backend)
            .then_some((POOLED_POLL_MS, "the default of a row behind a pooler")),
    }
}

/// The line that tells how often the nodes of a row behind a pooler poll, which tells those rows apart: none for a row
/// that is not behind a pooler.
pub(crate) fn poll_note(backend: Backend, options: &Options) -> Option<String> {
    if !behind_a_pooler(backend) {
        return None;
    }
    let (poll, source) = poll_of(backend, options)?;
    Some(format!(
        "[{}] nodes poll the Backend every {poll} ms ({source})",
        backend.name()
    ))
}

/// The Valkey the in-process benchmarks run against: the bench engine, held to the limits of the rig's Backend.
pub(crate) async fn start_in_process_redis() -> Result<ostrel_e2e::redis::Redis, BenchError> {
    Ok(ostrel_e2e::redis::Redis::start_limited(
        ostrel_e2e::redis::Server::Valkey8,
        Some(REDIS_LIMITS),
    )
    .await?)
}

/// The line that names the image of the server `redis` runs and the version it reports.
pub(crate) async fn engine_line_of(redis: &ostrel_e2e::redis::Redis) -> Result<String, BenchError> {
    Ok(ostrel_bench::engine::engine_line(
        &redis.server().image_reference(),
        &redis.info("server").await?,
    )?)
}

/// What every cluster of the rig is started with, whichever Backend its nodes share.
fn cluster_options_of(options: &Options, backend: Backend, settings: &Settings) -> ClusterOptions {
    let mut cluster_options = ClusterOptions::new(
        &options.node_binary.to_string_lossy(),
        &options.responder_binary.to_string_lossy(),
        1,
    );
    if backend == Backend::Redis {
        cluster_options.server = ostrel_e2e::redis::Server::Valkey8;
    }
    if let Some((poll, _source)) = poll_of(backend, options) {
        cluster_options.timing.poll_interval = std::time::Duration::from_millis(poll);
    }
    if let Some(heartbeat) = options.heartbeat_ms {
        cluster_options.timing.heartbeat_interval = std::time::Duration::from_millis(heartbeat);
    }
    cluster_options.extra = Extra {
        backend_latency: options
            .backend_latency_ms
            .map(std::time::Duration::from_millis),
        listener_max_connections: settings.connections.map(|held| {
            u32::try_from(held.saturating_add(CONNECTIONS_BEYOND_THE_HELD)).unwrap_or(u32::MAX)
        }),
        options: ConfigOptions {
            retry: settings.retry,
            op_timeout: settings.op_timeout,
            group_max_in_flight: options.group_limit,
            ..ConfigOptions::default()
        },
        redis_pool_size: options.redis_pool_size,
        profile_output: settings.profile.clone(),
        more_listeners: if settings.http {
            vec![HTTP_LISTENER.to_owned()]
        } else {
            Vec::new()
        },
        ..Extra::default()
    };
    cluster_options
}

/// The orders and billing contracts, pushed to the one node of `deployment`.
async fn push_contracts(deployment: &Deployment) -> Result<(), BenchError> {
    for (package, descriptor_set) in contracts() {
        let pushed = deployment
            .push_everywhere(0, package, descriptor_set)
            .await?;
        if pushed.status != 200 {
            return Err(format!("{package} was refused: {:?}", pushed.body).into());
        }
    }
    Ok(())
}

impl LocalRig {
    async fn responder_serving(
        &self,
        group: &str,
        capacity: u32,
        feed: bool,
    ) -> Result<ResponderProcess, BenchError> {
        let responder = match (&self.node, self.node.deployment()) {
            (_node, Some(deployment)) if feed => deployment.feed_responder(0, group, capacity)?,
            (_node, Some(deployment)) => deployment.responder(0, group, capacity)?,
            (Node::Dev(dev), None) => ResponderProcess::start(
                &self.responder_binary,
                &ResponderArgs {
                    instance_label: None,
                    endpoint: dev.data_endpoint(),
                    client_id: "bench".to_owned(),
                    secret: "bench-secret".to_owned(),
                    group: group.to_owned(),
                    capacity,
                    drain_timeout_ms: 3_000,
                    shipping: false,
                    broadcast: false,
                    notices: false,
                    feed,
                    token_endpoint: None,
                    clock_ahead_ms: 0,
                    second_group: None,
                    group_label_key: None,
                },
            )?,
            (_node, None) => return Err("the rig has no node to start a Responder of".into()),
        };
        responder.until_ready(GRACE * 3).await?;
        Ok(responder)
    }
}

impl Rig for LocalRig {
    fn client(&self) -> &Client {
        &self.client
    }

    /// The data endpoint of the node and an access token for it, fetched once: the connections of the connections
    /// benchmark present it, so that none of them asks the token endpoint for another.
    async fn endpoint_and_token(&self) -> Result<(String, String), BenchError> {
        Ok(match (&self.node, self.node.deployment()) {
            (_node, Some(deployment)) => (
                deployment.node(0).data_endpoint(),
                deployment.raw_client(0).await?.token().to_owned(),
            ),
            (Node::Dev(dev), None) => (
                dev.data_endpoint(),
                RawClient::connect(&dev.data_endpoint(), "bench", "bench-secret")
                    .await?
                    .token()
                    .to_owned(),
            ),
            (_node, None) => return Err("the rig has no node to ask for a token".into()),
        })
    }

    /// The base URL of the HTTP Listener and a client token, for a rig of a cluster that was started with one.
    async fn http_endpoint_and_token(&self) -> Result<(String, String), BenchError> {
        match self.node.deployment() {
            Some(deployment) => Ok((
                deployment
                    .node(0)
                    .listener_endpoint("bench-web", "http")
                    .ok_or("the node took no port for the HTTP Listener")?,
                deployment.raw_client(0).await?.token().to_owned(),
            )),
            None => Err("a node on the memory Backend has no HTTP Listener".into()),
        }
    }

    /// `count` callers of the node, each on a connection of its own.
    async fn callers(&self, count: usize) -> Result<Vec<Client>, BenchError> {
        let mut callers = Vec::with_capacity(count);
        for _ in 0..count {
            callers.push(match (&self.node, self.node.deployment()) {
                (_node, Some(deployment)) => deployment.client(0).await?,
                (Node::Dev(dev), None) => dev_client(dev).await?,
                (_node, None) => return Err("the rig has no node to connect a caller to".into()),
            });
        }
        Ok(callers)
    }

    /// What the Postgres has counted and its container used so far, for a rig on Postgres.
    async fn postgres_reading(
        &self,
    ) -> Result<Option<ostrel_bench::postgres_reading::Reading>, BenchError> {
        match &self.node {
            Node::Postgres(cluster) => Ok(Some(
                ostrel_bench::postgres_reading::read(&cluster.stack).await?,
            )),
            Node::Cluster(_) | Node::Dev(_) => Ok(None),
        }
    }

    /// What the Postgres has counted of each function of the Backend so far, for a rig on Postgres.
    async fn postgres_functions(
        &self,
    ) -> Result<Option<ostrel_bench::postgres_functions::FunctionsReading>, BenchError> {
        match &self.node {
            Node::Postgres(cluster) => Ok(Some(
                ostrel_bench::postgres_functions::FunctionsReading::parse(
                    &cluster
                        .stack
                        .sql(ostrel_bench::postgres_functions::FUNCTIONS_SQL)
                        .await?,
                )?,
            )),
            Node::Cluster(_) | Node::Dev(_) => Ok(None),
        }
    }

    /// What the container of the Postgres may use by its cgroup, for a rig on Postgres.
    async fn postgres_limits(&self) -> Result<Option<String>, BenchError> {
        match &self.node {
            Node::Postgres(cluster) => Ok(Some(cluster.stack.cgroup_limits().await?)),
            Node::Cluster(_) | Node::Dev(_) => Ok(None),
        }
    }

    /// What the Redis container may use by its cgroup, for a rig on Redis.
    async fn redis_limits(&self) -> Result<Option<String>, BenchError> {
        match &self.node {
            Node::Cluster(cluster) => Ok(Some(cluster.redis.cgroup_limits().await?)),
            Node::Postgres(_) | Node::Dev(_) => Ok(None),
        }
    }

    /// A section of the `INFO` report of the first Redis, for a rig on Redis.
    async fn redis_info(&self, section: &str) -> Result<Option<String>, BenchError> {
        match &self.node {
            Node::Cluster(cluster) => Ok(Some(cluster.redis.info(section).await?)),
            Node::Postgres(_) | Node::Dev(_) => Ok(None),
        }
    }

    async fn redis_infos(&self, section: &str) -> Result<Vec<String>, BenchError> {
        let mut reports = Vec::new();
        if let Node::Cluster(cluster) = &self.node {
            for shard in std::iter::once(&cluster.redis).chain(&cluster.more_shards) {
                reports.push(shard.info(section).await?);
            }
        }
        Ok(reports)
    }

    async fn shard_cpu_micros(&self) -> Result<Vec<u64>, BenchError> {
        let mut used = Vec::new();
        for report in self.redis_infos("cpu").await? {
            let section = section_of(&report, "CPU")
                .ok_or("the INFO report of a shard has no CPU section")?;
            used.push(parse_redis_cpu(&section)?.total());
        }
        Ok(used)
    }

    /// The text of the node's `/metrics`, for a rig that has a node.
    async fn node_metrics(&self) -> Result<Option<String>, BenchError> {
        match self.node.deployment() {
            Some(deployment) => Ok(Some(deployment.node(0).metrics().await?)),
            None => Ok(None),
        }
    }

    /// The command counters of the Redis, for a rig on Redis: the sum of every shard's.
    async fn redis_command_stats(&self) -> Result<Option<CommandStats>, BenchError> {
        match &self.node {
            Node::Cluster(_) => {
                let mut shards = Vec::new();
                for report in self.redis_infos("commandstats").await? {
                    shards.push(CommandStats::parse(&report)?);
                }
                Ok(Some(CommandStats::sum(&shards)))
            }
            Node::Postgres(_) | Node::Dev(_) => Ok(None),
        }
    }

    /// A Responder of `group` that serves every op the benchmarks call, ready once the node holds its
    /// registrations.
    async fn responder(&self, group: &str, capacity: u32) -> Result<ResponderProcess, BenchError> {
        self.responder_serving(group, capacity, false).await
    }

    /// As [`Rig::responder`], serving the `Feed` ops of the streaming benchmarks too.
    async fn feed_responder(
        &self,
        group: &str,
        capacity: u32,
    ) -> Result<ResponderProcess, BenchError> {
        self.responder_serving(group, capacity, true).await
    }

    /// How many entries the channel `direction` of the call `call_id` holds in the Backend now, for a rig on Redis.
    async fn stream_entries(
        &self,
        call_id: &str,
        direction: &str,
    ) -> Result<Option<u64>, BenchError> {
        match &self.node {
            Node::Cluster(cluster) if cluster.more_shards.is_empty() => Ok(Some(
                cluster.redis.stream_entries(call_id, direction).await?,
            )),
            Node::Cluster(_) => {
                Err("a rig of several shards does not know which holds a call's entries".into())
            }
            Node::Postgres(_) | Node::Dev(_) => Ok(None),
        }
    }

    /// A field of the hash of the call `call_id` in Redis, for a rig on Redis.
    async fn call_field(&self, call_id: &str, field: &str) -> Result<Option<String>, BenchError> {
        match &self.node {
            Node::Cluster(cluster) if cluster.more_shards.is_empty() => {
                Ok(Some(cluster.redis.call_field(call_id, field).await?))
            }
            Node::Cluster(_) => {
                Err("a rig of several shards does not know which holds a call's record".into())
            }
            Node::Postgres(_) | Node::Dev(_) => Ok(None),
        }
    }

    fn process(&self) -> Result<Option<NodeProcess>, BenchError> {
        Ok(Some(NodeProcess::of(self.node_pid()?)))
    }
}

async fn dev_client(dev: &DevNode) -> Result<Client, BenchError> {
    let endpoint: Endpoint = dev.data_endpoint().parse()?;
    Ok(Client::connect(&Config::new(
        endpoint,
        Credentials::ClientSecret {
            client_id: "bench".parse::<ClientId>()?,
            secret: ClientSecret::try_from("bench-secret".to_owned())?,
        },
    ))
    .await?)
}

pub(crate) fn contracts() -> [(&'static str, &'static [u8]); 2] {
    [
        (BILLING_PACKAGE, billing_contract::DESCRIPTOR_SET),
        (example_contract::PACKAGE, example_contract::DESCRIPTOR_SET),
    ]
}

#[cfg(test)]
#[path = "rig_test.rs"]
mod rig_test;
