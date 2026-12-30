//! The command line of the harness.

use std::path::{Path, PathBuf};

use ostrel_gateway_proto::identifiers::SLOT_COUNT;

use crate::postgres::{PostgresRig, durability_of};
use crate::remote::{RemoteFlags, refused_flag};

const NODE_BINARY: &str = "ostrel";
const RESPONDER_BINARY: &str = "ostrel-e2e-responder";
const DEFAULT_CALLS: usize = 2_000;
/// The connections the parties of a watch share: well under the streams a node accepts on one connection.
const DEFAULT_WATCH_CONNECTIONS: usize = 20;
const DEFAULT_RUNS: usize = 5;
/// The connections per node of the performance targets.
const DEFAULT_CONNECTIONS: usize = 20_000;
const DEFAULT_RESPONDERS: usize = 1;

/// Why a command line is not one the harness runs on.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ArgsError {
    #[error("`{0}` is not an argument of the harness")]
    Unknown(String),
    #[error("`{0}` needs a value")]
    NoValue(String),
    #[error("`{flag}` is {value}, which is not a number")]
    NotANumber { flag: &'static str, value: String },
    #[error("`--calls` is zero: a benchmark needs at least one call")]
    NoCalls,
    #[error("`--poll-ms` is zero: a poll interval must be positive")]
    NoPoll,
    #[error("`--heartbeat-ms` is zero: a heartbeat interval must be positive")]
    NoHeartbeat,
    #[error(
        "`--backend-latency-ms` is zero: a Backend with no latency is the run without the flag"
    )]
    NoLatency,
    #[error("`--watch-connections` is zero: the parties of a watch need a connection")]
    NoConnections,
    #[error("`--shards` is zero: a Backend needs at least one shard")]
    NoShards,
    #[error("`--shards` is {found}, more than the {SLOT_COUNT} slots there are to share")]
    MoreShardsThanSlots { found: u16 },
    #[error("`--shard-vcpus` is zero: a shard needs at least one vCPU")]
    NoShardVcpus,
    #[error("`{flag}` belongs to a run on Redis alone: give `--backend redis`")]
    ShardFlagBesideNoRedis { flag: &'static str },
    #[error("`--runs` is zero: a benchmark needs at least one run")]
    NoRuns,
    #[error("`--connections` is zero: the benchmark that opens connections needs at least one")]
    NoConnectionsToOpen,
    #[error("`--responders` is zero: a call needs a Responder to serve it")]
    NoResponders,
    #[error("`--group-limit` is zero: no attempt of the op could run in a group")]
    NoGroupLimit,
    #[error(
        "`--group-limit` is not honoured by `{benchmark}`: it calls the Backend in process, against no node to give the limit to"
    )]
    GroupLimitInProcess { benchmark: String },
    #[error(transparent)]
    RunningAttempts(#[from] crate::claim_cost::CountError),
    #[error(transparent)]
    UnknownBenchmark(#[from] crate::selection::UnknownBenchmark),
    #[error("`{0}` is not a Backend the harness runs on: redis, memory, postgres, both or all")]
    UnknownBackend(String),
    #[error(transparent)]
    UnknownPostgresSetting(#[from] crate::postgres::UnknownSetting),
    #[error("`{flag}` belongs to a run on Postgres: give `--backend postgres` or `--backend all`")]
    PostgresFlagWithoutPostgres { flag: &'static str },
    #[error(transparent)]
    Remote(#[from] crate::remote::RemoteRefusal),
    #[error("{0}")]
    PoolSize(String),
}

/// The Backends the benchmarks run on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backends {
    Redis,
    Memory,
    /// Postgres, as the row of the record says: how the nodes reach it and whether its commits wait for the disk.
    Postgres(PostgresRig),
    /// Redis and then memory.
    Both,
    /// Memory, Redis and Postgres, the Postgres rows as [`Backends::Postgres`] says.
    All(PostgresRig),
}

/// What a run is asked to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    pub node_binary: PathBuf,
    pub responder_binary: PathBuf,
    pub backends: Backends,
    /// The benchmarks to run, by name; none means all of them.
    pub only: Vec<String>,
    /// How many calls the call benchmarks make.
    pub calls: usize,
    /// The claim poll interval of the nodes, in milliseconds; unset leaves the harness's own, and the nodes behind a
    /// pooler their own default.
    pub poll_ms: Option<u64>,
    /// The heartbeat interval of the nodes, in milliseconds, which is when a registration's credits reach the Backend
    /// again; unset leaves the harness's own, which no run of a benchmark reaches.
    pub heartbeat_ms: Option<u64>,
    /// How long each chunk between a node and its Backend, Redis or Postgres, is kept, in each direction, in
    /// milliseconds: a Backend that answers slowly; unset leaves the node on the Backend directly.
    pub backend_latency_ms: Option<u64>,
    /// How many client connections the parties of the watch benchmark share.
    pub watch_connections: usize,
    /// How many times each benchmark runs, each on a rig of its own.
    pub runs: usize,
    /// How many connections the connections benchmark tries to hold open on one node.
    pub connections: usize,
    /// How many Responders, each with a Session of its own, serve the unary call benchmarks and the decomposition.
    pub responders: usize,
    /// How many attempts of an unlimited op the claim-cost benchmark has running in the claimer's group, besides the
    /// row with none.
    pub running_attempts: Vec<usize>,
    /// The directory a profile of each benchmark's node is written to; unset takes none.
    pub profile: Option<PathBuf>,
    /// What the remote rig is given, for a run that asks for it by its first argument.
    pub remote: Option<crate::remote::RemoteInput>,
    /// How many shard servers the Redis of a local rig is made of; one is the Backend of the baseline.
    pub shards: u16,
    /// The vCPUs each shard server may use when the run does not leave them at the size of the baseline's Redis.
    pub shard_vcpus: Option<u32>,
    /// The `group_max_in_flight` the node gives every op, so that its claims take the group lock; unset leaves the ops
    /// without a group limit.
    pub group_limit: Option<u32>,
    /// The command connections each node opens to Redis, from `OSTREL_BENCH_REDIS_POOL_SIZE`; unset leaves the nodes' own.
    pub redis_pool_size: Option<u32>,
}

impl Options {
    /// The options `args` ask for; the binaries not named are the ones in `binaries`.
    pub fn parse(
        args: impl IntoIterator<Item = String>,
        binaries: &Path,
    ) -> Result<Self, ArgsError> {
        Self::parse_with_env(args, binaries, &|_name| None)
    }

    /// As [`Options::parse`], reading the secrets the remote rig names from `env`.
    pub fn parse_with_env(
        args: impl IntoIterator<Item = String>,
        binaries: &Path,
        env: &dyn Fn(&str) -> Option<String>,
    ) -> Result<Self, ArgsError> {
        let mut options = Self {
            node_binary: binaries.join(NODE_BINARY),
            responder_binary: binaries.join(RESPONDER_BINARY),
            backends: Backends::Both,
            only: Vec::new(),
            calls: DEFAULT_CALLS,
            poll_ms: None,
            heartbeat_ms: None,
            backend_latency_ms: None,
            watch_connections: DEFAULT_WATCH_CONNECTIONS,
            runs: DEFAULT_RUNS,
            connections: DEFAULT_CONNECTIONS,
            responders: DEFAULT_RESPONDERS,
            running_attempts: crate::claim_cost::DEFAULT_RUNNING.to_vec(),
            profile: None,
            remote: None,
            shards: 1,
            shard_vcpus: None,
            group_limit: None,
            redis_pool_size: crate::pool_size::pool_size(
                env(crate::pool_size::POOL_SIZE_VARIABLE).as_deref(),
            )
            .map_err(ArgsError::PoolSize)?,
        };
        let args: Vec<String> = args.into_iter().collect();
        if args.first().is_some_and(|first| first == "remote") {
            for pair in args.get(1..).unwrap_or_default().chunks(2) {
                if let [flag, value] = pair
                    && let Some(refused) = refused_flag(flag, value)
                {
                    return Err(refused.into());
                }
            }
        }
        let mut shard_flags = ShardFlags::default();
        let mut args = args.into_iter().peekable();
        let mut route = None;
        let mut synchronous_commit = None;
        let mut remote = args
            .next_if(|first| first == "remote")
            .map(|_remote| RemoteFlags::default());
        while let Some(flag) = args.next() {
            let value = args
                .next()
                .ok_or_else(|| ArgsError::NoValue(flag.clone()))?;
            if let Some(flags) = remote.as_mut() {
                if let Some(refused) = refused_flag(&flag, &value) {
                    return Err(refused.into());
                }
                if flags.accept(&flag, &value, env)? {
                    continue;
                }
            }
            match flag.as_str() {
                "--node-binary" => options.node_binary = value.into(),
                "--responder-binary" => options.responder_binary = value.into(),
                "--backend" => options.backends = backends(value)?,
                "--only" => options.only.push(value),
                "--calls" => options.calls = calls(&value)?,
                "--poll-ms" => options.poll_ms = Some(poll_ms(&value)?),
                "--heartbeat-ms" => options.heartbeat_ms = Some(heartbeat_ms(&value)?),
                "--backend-latency-ms" => {
                    options.backend_latency_ms = Some(backend_latency_ms(&value)?);
                }
                "--watch-connections" => options.watch_connections = connections(&value)?,
                "--runs" => options.runs = runs(&value)?,
                "--connections" => options.connections = connections_to_open(&value)?,
                "--responders" => options.responders = responders(&value)?,
                "--running-attempts" => {
                    options.running_attempts = crate::claim_cost::counts_of(&value)?;
                }
                "--group-limit" => options.group_limit = Some(group_limit(&value)?),
                "--profile" => options.profile = Some(value.into()),
                "--shards" => {
                    options.shards = shards(&value)?;
                    shard_flags.shards = true;
                }
                "--shard-vcpus" => {
                    options.shard_vcpus = Some(shard_vcpus(&value)?);
                    shard_flags.vcpus = true;
                }
                "--postgres-route" => route = Some(crate::postgres::Route::parse(&value)?),
                "--postgres-synchronous-commit" => {
                    synchronous_commit = Some(durability_of(&value)?);
                }
                _unknown => return Err(ArgsError::Unknown(flag)),
            }
        }
        crate::selection::check(&options.only)?;
        options.backends = with_postgres_rig(options.backends, route, synchronous_commit)?;
        refuse_shards_beside_no_redis(&options, &shard_flags)?;
        refuse_group_limit_beside_in_process(&options)?;
        if remote.is_some() && !matches!(options.backends, Backends::Postgres(_)) {
            options.backends = Backends::Redis;
        }
        options.remote = remote
            .map(|flags| flags.finish(options.backends))
            .transpose()?;
        Ok(options)
    }
}

/// `backends` with the flags of the Postgres rows applied, which only Postgres takes.
fn with_postgres_rig(
    backends: Backends,
    route: Option<crate::postgres::Route>,
    durability: Option<crate::postgres::Durability>,
) -> Result<Backends, ArgsError> {
    let applied = |rig: PostgresRig| PostgresRig {
        route: route.unwrap_or(rig.route),
        durability: durability.unwrap_or(rig.durability),
    };
    match backends {
        Backends::Postgres(rig) => return Ok(Backends::Postgres(applied(rig))),
        Backends::All(rig) => return Ok(Backends::All(applied(rig))),
        Backends::Redis | Backends::Memory | Backends::Both => {}
    }
    let flag = match (route, durability) {
        (Some(_route), _durability) => "--postgres-route",
        (None, Some(_durability)) => "--postgres-synchronous-commit",
        (None, None) => return Ok(backends),
    };
    Err(ArgsError::PostgresFlagWithoutPostgres { flag })
}

/// Which flags of the shards the command line gave.
#[derive(Default)]
struct ShardFlags {
    shards: bool,
    vcpus: bool,
}

/// A run with more than one shard, or with a shard size of its own, is a run on Redis alone: the other Backends have
/// no shards, and a run on several of them would put the shards on one row and not the others.
fn refuse_shards_beside_no_redis(options: &Options, given: &ShardFlags) -> Result<(), ArgsError> {
    if options.remote.is_some() || matches!(options.backends, Backends::Redis) {
        return Ok(());
    }
    if given.shards && options.shards > 1 {
        return Err(ArgsError::ShardFlagBesideNoRedis { flag: "--shards" });
    }
    if given.vcpus {
        return Err(ArgsError::ShardFlagBesideNoRedis {
            flag: "--shard-vcpus",
        });
    }
    Ok(())
}

fn refuse_group_limit_beside_in_process(options: &Options) -> Result<(), ArgsError> {
    if options.group_limit.is_none() {
        return Ok(());
    }
    match crate::selection::to_run(&options.only)
        .into_iter()
        .find(|name| crate::selection::runs_in_process(name))
    {
        Some(name) => Err(ArgsError::GroupLimitInProcess {
            benchmark: name.to_owned(),
        }),
        None => Ok(()),
    }
}

fn shards(value: &str) -> Result<u16, ArgsError> {
    match value.parse::<u16>() {
        Ok(0) => Err(ArgsError::NoShards),
        Ok(found) if found > SLOT_COUNT => Err(ArgsError::MoreShardsThanSlots { found }),
        Ok(shards) => Ok(shards),
        Err(_not_a_number) => Err(ArgsError::NotANumber {
            flag: "--shards",
            value: value.to_owned(),
        }),
    }
}

fn shard_vcpus(value: &str) -> Result<u32, ArgsError> {
    match value.parse::<u32>() {
        Ok(0) => Err(ArgsError::NoShardVcpus),
        Ok(vcpus) => Ok(vcpus),
        Err(_not_a_number) => Err(ArgsError::NotANumber {
            flag: "--shard-vcpus",
            value: value.to_owned(),
        }),
    }
}

fn backends(name: String) -> Result<Backends, ArgsError> {
    match name.as_str() {
        "redis" => Ok(Backends::Redis),
        "memory" => Ok(Backends::Memory),
        "postgres" => Ok(Backends::Postgres(PostgresRig::default())),
        "both" => Ok(Backends::Both),
        "all" => Ok(Backends::All(PostgresRig::default())),
        _unknown => Err(ArgsError::UnknownBackend(name)),
    }
}

fn calls(value: &str) -> Result<usize, ArgsError> {
    match value.parse::<usize>() {
        Ok(0) => Err(ArgsError::NoCalls),
        Ok(calls) => Ok(calls),
        Err(_not_a_number) => Err(ArgsError::NotANumber {
            flag: "--calls",
            value: value.to_owned(),
        }),
    }
}

fn poll_ms(value: &str) -> Result<u64, ArgsError> {
    match value.parse::<u64>() {
        Ok(0) => Err(ArgsError::NoPoll),
        Ok(poll) => Ok(poll),
        Err(_not_a_number) => Err(ArgsError::NotANumber {
            flag: "--poll-ms",
            value: value.to_owned(),
        }),
    }
}

fn heartbeat_ms(value: &str) -> Result<u64, ArgsError> {
    match value.parse::<u64>() {
        Ok(0) => Err(ArgsError::NoHeartbeat),
        Ok(heartbeat) => Ok(heartbeat),
        Err(_not_a_number) => Err(ArgsError::NotANumber {
            flag: "--heartbeat-ms",
            value: value.to_owned(),
        }),
    }
}

fn backend_latency_ms(value: &str) -> Result<u64, ArgsError> {
    match value.parse::<u64>() {
        Ok(0) => Err(ArgsError::NoLatency),
        Ok(latency) => Ok(latency),
        Err(_not_a_number) => Err(ArgsError::NotANumber {
            flag: "--backend-latency-ms",
            value: value.to_owned(),
        }),
    }
}

fn connections(value: &str) -> Result<usize, ArgsError> {
    match value.parse::<usize>() {
        Ok(0) => Err(ArgsError::NoConnections),
        Ok(connections) => Ok(connections),
        Err(_not_a_number) => Err(ArgsError::NotANumber {
            flag: "--watch-connections",
            value: value.to_owned(),
        }),
    }
}

fn runs(value: &str) -> Result<usize, ArgsError> {
    match value.parse::<usize>() {
        Ok(0) => Err(ArgsError::NoRuns),
        Ok(runs) => Ok(runs),
        Err(_not_a_number) => Err(ArgsError::NotANumber {
            flag: "--runs",
            value: value.to_owned(),
        }),
    }
}

fn responders(value: &str) -> Result<usize, ArgsError> {
    match value.parse::<usize>() {
        Ok(0) => Err(ArgsError::NoResponders),
        Ok(responders) => Ok(responders),
        Err(_not_a_number) => Err(ArgsError::NotANumber {
            flag: "--responders",
            value: value.to_owned(),
        }),
    }
}

fn group_limit(value: &str) -> Result<u32, ArgsError> {
    match value.parse::<u32>() {
        Ok(0) => Err(ArgsError::NoGroupLimit),
        Ok(limit) => Ok(limit),
        Err(_not_a_number) => Err(ArgsError::NotANumber {
            flag: "--group-limit",
            value: value.to_owned(),
        }),
    }
}

fn connections_to_open(value: &str) -> Result<usize, ArgsError> {
    match value.parse::<usize>() {
        Ok(0) => Err(ArgsError::NoConnectionsToOpen),
        Ok(connections) => Ok(connections),
        Err(_not_a_number) => Err(ArgsError::NotANumber {
            flag: "--connections",
            value: value.to_owned(),
        }),
    }
}

#[cfg(test)]
#[path = "args_test.rs"]
mod args_test;

#[cfg(test)]
#[path = "args_postgres_test.rs"]
mod args_postgres_test;
