//! What the remote rig is given: where the nodes are, who it is to them, where the Backend is and how to reset it.

use std::net::IpAddr;

use crate::args::Backends;
use crate::postgres::{SchemaError, check_prefix};

/// A value that never shows in debug output.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Secret(..)")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeUrls {
    pub data: String,
    pub control: String,
    pub ops: String,
    pub http: Option<String>,
}

impl NodeUrls {
    pub fn new(data: &str, control: &str, ops: &str) -> Self {
        Self {
            data: data.to_owned(),
            control: control.to_owned(),
            ops: ops.to_owned(),
            http: None,
        }
    }

    #[must_use]
    pub fn with_http(mut self, http: &str) -> Self {
        self.http = Some(http.to_owned());
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeSource {
    Listed(Vec<NodeUrls>),
    Named {
        name: String,
        data_port: u16,
        control_port: u16,
        ops_port: u16,
        http_port: Option<u16>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlAuth {
    ClientSecret { id: String, secret: Secret },
    Token(Secret),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteInput {
    pub nodes: NodeSource,
    pub client_id: String,
    pub client_secret: Secret,
    pub control: ControlAuth,
    /// The url of the Backend the rig reads `INFO` from and the in-process benchmarks run on: the user it names must
    /// be allowed the keys under `key_prefix` and the commands those benchmarks use. On Postgres it is the server's
    /// url, and the user must be allowed to create schemas that begin with `key_prefix`.
    pub backend_url: Secret,
    /// The keyspace the in-process benchmarks write under, which is not the nodes' own: the reset the rig is given
    /// reclaims what they leave, and the rig itself never unlinks. On Postgres it is the start of the names of the
    /// schemas they create, which the reset drops.
    pub key_prefix: String,
    /// The name the data listener of a node carries in `ostrel_connections`.
    pub data_listener: String,
    /// How many nodes every establishing must find: the listed ones, or what a name must resolve to.
    pub expected_nodes: usize,
    pub reset_command: String,
}

/// The nodes a name is expected to resolve to where `--expected-nodes` does not say.
pub const DEFAULT_EXPECTED_NODES: usize = 3;

/// The listener name the repository's own configuration examples give the data listener.
pub const DEFAULT_DATA_LISTENER: &str = "internal";

/// Why the remote rig is not run as asked: a benchmark or flag it cannot honour, or an input it was not given.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RemoteRefusal {
    #[error(
        "`decomposition` is not run remotely: it reads the /proc of a node, which the remote rig has no way to see"
    )]
    Decomposition,
    #[error(
        "`slow-backend` is not run remotely: it puts a latency on the link to the Backend, and the network of a remote run is real"
    )]
    SlowBackend,
    #[error(
        "`revision-sweep` is not run remotely: it changes the configuration of a node for one run, and the remote rig starts no node"
    )]
    RevisionSweep,
    #[error(
        "`{0}` is not run remotely: it reads the command counters of the whole Backend server, which on the remote rig the nodes' own loops share, so its figures would not be the benchmark's"
    )]
    ServerWideCounters(String),
    #[error("`--profile` is not run remotely: the released image is built without profiling")]
    Profile,
    #[error(
        "`--poll-ms` is not run remotely: it changes the configuration of a node for one run, and the remote rig starts no node"
    )]
    PollMs,
    #[error(
        "`--heartbeat-ms` is not run remotely: it changes the configuration of a node for one run, and the remote rig starts no node"
    )]
    HeartbeatMs,
    #[error(
        "`--backend-latency-ms` is not run remotely: the network between a node and its Backend is real"
    )]
    BackendLatency,
    #[error(
        "`--shards` is not run remotely: the shards of a remote run are the ones its nodes were deployed with"
    )]
    Shards,
    #[error(
        "`--shard-vcpus` is not run remotely: the size of the shards of a remote run is the deployment's"
    )]
    ShardVcpus,
    #[error("`--node-binary` is not run remotely: the remote rig starts no node")]
    NodeBinary,
    #[error(
        "`--group-limit` is not run remotely: it changes the configuration of a node for one run, and the remote rig starts no node"
    )]
    GroupLimit,
    #[error(
        "`--backend {0}` is not run remotely: the remote rig measures the one Backend the nodes were given, which `--backend redis` or `--backend postgres` names"
    )]
    Backend(String),
    #[error(
        "the remote rig has no node: give `--node <data-url>,<control-url>,<ops-url>[,<http-url>]` for each node, or `--nodes-name <name>` with `--data-port`, `--control-port` and `--ops-port`"
    )]
    NoNode,
    #[error("`--node` is `{0}`, which is not `<data-url>,<control-url>,<ops-url>[,<http-url>]`")]
    BadNode(String),
    #[error("`--node` and `--nodes-name` both name the nodes: give one of them")]
    NodesTwice,
    #[error(
        "`--nodes-name` needs `--data-port`, `--control-port` and `--ops-port`: `{0}` is missing"
    )]
    NoPort(&'static str),
    #[error(
        "`--http-port` goes with `--nodes-name`: give each listed node its HTTP Listener as the fourth part of `--node`"
    )]
    HttpPortOfListedNodes,
    #[error(
        "the node `{0}` has no HTTP Listener url: give it as the fourth part of `--node`, or `--http-port` with `--nodes-name`"
    )]
    NoHttpListener(String),
    #[error("`{flag}` is {value}, which is not a port")]
    NotAPort { flag: &'static str, value: String },
    #[error("the remote rig has no credentials: give `--client-id` and `--client-secret-env`")]
    NoCredentials,
    #[error(
        "the remote rig has no control credentials: give `--admin-id` with `--admin-secret-env`, or `--control-token-env`"
    )]
    NoControlCredentials,
    #[error("the remote rig has no Backend url: give `--backend-url-env`")]
    NoBackendUrl,
    #[error("the remote rig has no key prefix: give `--key-prefix`")]
    NoKeyPrefix,
    #[error("the remote rig has no schema prefix: give `--schema-prefix`")]
    NoSchemaPrefix,
    #[error("`--key-prefix` is a Redis keyspace: a remote run on Postgres takes `--schema-prefix`")]
    KeyPrefixOnPostgres,
    #[error("`--schema-prefix` is a Postgres schema: a remote run on Redis takes `--key-prefix`")]
    SchemaPrefixOnRedis,
    #[error(
        "`--schema-prefix` is `{0}`, which is not the start of a schema name: it holds only lowercase letters, digits and underscores, begins with a lowercase letter or an underscore, and does not begin with pg_"
    )]
    SchemaPrefixNotAnIdentifier(String),
    #[error(
        "`--schema-prefix` is `{prefix}`, which is longer than {longest} bytes: the benchmark's name and an id follow it in a schema name of 63 bytes at most"
    )]
    SchemaPrefixTooLong { prefix: String, longest: usize },
    #[error(
        "`--schema-prefix` is `{0}`, which does not end in `_`: the benchmark's name follows it at once, and a grant over `{0}*` would also cover every other schema that begins with it"
    )]
    SchemaPrefixNotDelimited(String),
    #[error(
        "the Backend url of `--backend-url-env` is not a Postgres url: it begins `postgres://` or `postgresql://`"
    )]
    BackendUrlNotPostgres,
    #[error(
        "the Backend url of `--backend-url-env` is a Postgres url: a remote run on Postgres takes `--backend postgres`"
    )]
    PostgresUrlOnRedis,
    #[error(
        "`--postgres-route` is not run remotely: the remote rig starts no Postgres and no pooler"
    )]
    PostgresRoute,
    #[error(
        "`--postgres-synchronous-commit` is not run remotely: the remote rig starts no Postgres"
    )]
    PostgresSynchronousCommit,
    #[error(
        "`--key-prefix` is `{0}`, which does not end in `:`: the keys of each benchmark follow it at once, and a rule over `{0}*` would also cover every other keyspace that begins with it"
    )]
    KeyPrefixNotDelimited(String),
    #[error("`--expected-nodes` is `{0}`, which is not a count of one or more nodes")]
    BadExpectedNodes(String),
    #[error("`--expected-nodes` is {given} but {listed} nodes are listed with `--node`")]
    ExpectedNodesOfListed { given: usize, listed: usize },
    #[error(
        "`--data-listener` is empty: give the name the data listener carries in `ostrel_connections`"
    )]
    NoDataListener,
    #[error(
        "`stream-window` is not run remotely: it reads the entries of a call's stream in the Backend and the memory of a node, and the remote rig reads neither, so its row would hold no figure"
    )]
    StreamWindow,
    #[error("the remote rig has no reset command: give `--reset-command`")]
    NoResetCommand,
    #[error("`{flag}` names `{name}`, which is not set in the environment")]
    NotInTheEnvironment { flag: String, name: String },
}

/// The benchmarks the remote rig runs, in the order a run measures them.
pub const ALLOWED_BENCHMARKS: [&str; 11] = [
    "unary",
    "storm",
    "http",
    "watch",
    "retry",
    "claim",
    "branches",
    "waiters",
    "herd",
    "connections",
    "streams",
];

/// Why a benchmark is not run remotely, if it is not.
pub fn refused_benchmark(name: &str) -> Option<RemoteRefusal> {
    match name {
        "decomposition" => Some(RemoteRefusal::Decomposition),
        "slow-backend" => Some(RemoteRefusal::SlowBackend),
        "revision-sweep" => Some(RemoteRefusal::RevisionSweep),
        "stream-window" => Some(RemoteRefusal::StreamWindow),
        "claim-cost" | "members-share" => Some(RemoteRefusal::ServerWideCounters(name.to_owned())),
        _allowed => None,
    }
}

/// The benchmarks a remote run measures when `only` names the ones asked for: the local selection less what the
/// remote rig refuses, so that the default set is the allowed ones that are not opt-in.
pub fn to_run(only: &[String]) -> Vec<&'static str> {
    crate::selection::to_run(only)
        .into_iter()
        .filter(|name| refused_benchmark(name).is_none())
        .collect()
}

/// Why a flag with its value is not honoured remotely, if it is not.
pub fn refused_flag(flag: &str, value: &str) -> Option<RemoteRefusal> {
    match (flag, value) {
        ("--profile", _) => Some(RemoteRefusal::Profile),
        ("--poll-ms", _) => Some(RemoteRefusal::PollMs),
        ("--heartbeat-ms", _) => Some(RemoteRefusal::HeartbeatMs),
        ("--backend-latency-ms", _) => Some(RemoteRefusal::BackendLatency),
        ("--shards", _) => Some(RemoteRefusal::Shards),
        ("--shard-vcpus", _) => Some(RemoteRefusal::ShardVcpus),
        ("--node-binary", _) => Some(RemoteRefusal::NodeBinary),
        ("--group-limit", _) => Some(RemoteRefusal::GroupLimit),
        ("--postgres-route", _) => Some(RemoteRefusal::PostgresRoute),
        ("--postgres-synchronous-commit", _) => Some(RemoteRefusal::PostgresSynchronousCommit),
        ("--backend", "memory" | "both" | "all") => Some(RemoteRefusal::Backend(value.to_owned())),
        ("--only", name) => refused_benchmark(name),
        _honoured => None,
    }
}

type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

/// The flags of the remote rig as they are read, before it is known that none is missing.
#[derive(Default)]
pub struct RemoteFlags {
    listed: Vec<NodeUrls>,
    name: Option<String>,
    data_port: Option<u16>,
    control_port: Option<u16>,
    ops_port: Option<u16>,
    http_port: Option<u16>,
    client_id: Option<String>,
    client_secret: Option<Secret>,
    admin_id: Option<String>,
    admin_secret: Option<Secret>,
    control_token: Option<Secret>,
    backend_url: Option<Secret>,
    key_prefix: Option<String>,
    schema_prefix: Option<String>,
    data_listener: Option<String>,
    expected_nodes: Option<usize>,
    reset_command: Option<String>,
}

fn port(flag: &'static str, value: &str) -> Result<u16, RemoteRefusal> {
    value
        .parse()
        .map_err(|_not_a_port| RemoteRefusal::NotAPort {
            flag,
            value: value.to_owned(),
        })
}

fn secret(flag: &str, name: &str, env: Env<'_>) -> Result<Secret, RemoteRefusal> {
    env(name)
        .map(Secret::new)
        .ok_or_else(|| RemoteRefusal::NotInTheEnvironment {
            flag: flag.to_owned(),
            name: name.to_owned(),
        })
}

impl RemoteFlags {
    /// Takes `flag` if it is one of the remote rig's: whether it was.
    pub fn accept(&mut self, flag: &str, value: &str, env: Env<'_>) -> Result<bool, RemoteRefusal> {
        match flag {
            "--node" => {
                let urls: Vec<&str> = value.split(',').collect();
                let node = match urls.as_slice() {
                    [data, control, ops] => NodeUrls::new(data, control, ops),
                    [data, control, ops, http] => NodeUrls::new(data, control, ops).with_http(http),
                    _else => return Err(RemoteRefusal::BadNode(value.to_owned())),
                };
                self.listed.push(node);
            }
            "--nodes-name" => self.name = Some(value.to_owned()),
            "--data-port" => self.data_port = Some(port("--data-port", value)?),
            "--control-port" => self.control_port = Some(port("--control-port", value)?),
            "--ops-port" => self.ops_port = Some(port("--ops-port", value)?),
            "--http-port" => self.http_port = Some(port("--http-port", value)?),
            "--client-id" => self.client_id = Some(value.to_owned()),
            "--client-secret-env" => self.client_secret = Some(secret(flag, value, env)?),
            "--admin-id" => self.admin_id = Some(value.to_owned()),
            "--admin-secret-env" => self.admin_secret = Some(secret(flag, value, env)?),
            "--control-token-env" => self.control_token = Some(secret(flag, value, env)?),
            "--backend-url-env" => self.backend_url = Some(secret(flag, value, env)?),
            "--key-prefix" => self.key_prefix = Some(value.to_owned()),
            "--schema-prefix" => self.schema_prefix = Some(value.to_owned()),
            "--expected-nodes" => {
                self.expected_nodes = Some(
                    value
                        .parse::<usize>()
                        .ok()
                        .filter(|count| *count > 0)
                        .ok_or_else(|| RemoteRefusal::BadExpectedNodes(value.to_owned()))?,
                );
            }
            "--data-listener" => self.data_listener = Some(value.to_owned()),
            "--reset-command" => self.reset_command = Some(value.to_owned()),
            _not_the_remote_rigs => return Ok(false),
        }
        Ok(true)
    }

    /// The input of the remote rig on `backends`, or the first thing it lacks.
    pub fn finish(self, backends: Backends) -> Result<RemoteInput, RemoteRefusal> {
        let expected_nodes = match (self.listed.len(), self.expected_nodes) {
            (0, given) => given.unwrap_or(DEFAULT_EXPECTED_NODES),
            (listed, None) => listed,
            (listed, Some(given)) if given == listed => listed,
            (listed, Some(given)) => {
                return Err(RemoteRefusal::ExpectedNodesOfListed { given, listed });
            }
        };
        let nodes = match (self.listed.is_empty(), self.name) {
            (false, Some(_name)) => return Err(RemoteRefusal::NodesTwice),
            (true, None) => return Err(RemoteRefusal::NoNode),
            (false, None) if self.http_port.is_some() => {
                return Err(RemoteRefusal::HttpPortOfListedNodes);
            }
            (false, None) => NodeSource::Listed(self.listed),
            (true, Some(name)) => NodeSource::Named {
                name,
                data_port: self.data_port.ok_or(RemoteRefusal::NoPort("--data-port"))?,
                control_port: self
                    .control_port
                    .ok_or(RemoteRefusal::NoPort("--control-port"))?,
                ops_port: self.ops_port.ok_or(RemoteRefusal::NoPort("--ops-port"))?,
                http_port: self.http_port,
            },
        };
        let (Some(client_id), Some(client_secret)) = (self.client_id, self.client_secret) else {
            return Err(RemoteRefusal::NoCredentials);
        };
        let control = match (self.control_token, self.admin_id, self.admin_secret) {
            (Some(token), _id, _secret) => ControlAuth::Token(token),
            (None, Some(id), Some(secret)) => ControlAuth::ClientSecret { id, secret },
            (None, _id, _secret) => return Err(RemoteRefusal::NoControlCredentials),
        };
        let backend_url = self.backend_url.ok_or(RemoteRefusal::NoBackendUrl)?;
        let key_prefix = match backends {
            Backends::Postgres(_rig) => {
                if !is_postgres_url(backend_url.expose()) {
                    return Err(RemoteRefusal::BackendUrlNotPostgres);
                }
                if self.key_prefix.is_some() {
                    return Err(RemoteRefusal::KeyPrefixOnPostgres);
                }
                schema_prefix(self.schema_prefix)?
            }
            Backends::Redis | Backends::Memory | Backends::Both | Backends::All(_) => {
                if is_postgres_url(backend_url.expose()) {
                    return Err(RemoteRefusal::PostgresUrlOnRedis);
                }
                if self.schema_prefix.is_some() {
                    return Err(RemoteRefusal::SchemaPrefixOnRedis);
                }
                match self.key_prefix.filter(|prefix| !prefix.is_empty()) {
                    Some(prefix) if prefix.ends_with(':') => prefix,
                    Some(prefix) => return Err(RemoteRefusal::KeyPrefixNotDelimited(prefix)),
                    None => return Err(RemoteRefusal::NoKeyPrefix),
                }
            }
        };
        Ok(RemoteInput {
            nodes,
            client_id,
            client_secret,
            control,
            backend_url,
            key_prefix,
            expected_nodes,
            data_listener: match self.data_listener {
                Some(name) if name.is_empty() => return Err(RemoteRefusal::NoDataListener),
                Some(name) => name,
                None => DEFAULT_DATA_LISTENER.to_owned(),
            },
            reset_command: self
                .reset_command
                .filter(|command| !command.is_empty())
                .ok_or(RemoteRefusal::NoResetCommand)?,
        })
    }
}

fn is_postgres_url(url: &str) -> bool {
    url.starts_with("postgres://") || url.starts_with("postgresql://")
}

/// The prefix the schemas of the in-process benchmarks begin with, which must give a schema name for each of them and
/// end where the benchmark's name begins.
fn schema_prefix(given: Option<String>) -> Result<String, RemoteRefusal> {
    let prefix = given
        .filter(|prefix| !prefix.is_empty())
        .ok_or(RemoteRefusal::NoSchemaPrefix)?;
    match check_prefix(&prefix) {
        Err(SchemaError::NotAnIdentifier(prefix)) => {
            Err(RemoteRefusal::SchemaPrefixNotAnIdentifier(prefix))
        }
        Err(SchemaError::TooLong { prefix, longest }) => {
            Err(RemoteRefusal::SchemaPrefixTooLong { prefix, longest })
        }
        Ok(()) if prefix.ends_with('_') => Ok(prefix),
        Ok(()) => Err(RemoteRefusal::SchemaPrefixNotDelimited(prefix)),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ResolveError {
    #[error("`{host}` does not resolve to any address: {why}")]
    Unresolved { host: String, why: String },
    #[error("the node name `{name}` resolved to no address")]
    NoAddresses { name: String },
}

/// The host of a url, without its scheme, port or path.
fn host_of(url: &str) -> &str {
    let authority = url.split_once("://").map_or(url, |(_scheme, rest)| rest);
    let authority = authority.split('/').next().unwrap_or(authority);
    match authority.rsplit_once(':') {
        Some((host, _port)) => host,
        None => authority,
    }
}

fn address_in_url(address: IpAddr) -> String {
    match address {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => format!("[{v6}]"),
    }
}

/// The nodes the source names, each host checked to resolve; a name stands for a node on each distinct address it
/// resolves to, in address order.
pub fn resolve(
    nodes: &NodeSource,
    lookup: &dyn Fn(&str) -> std::io::Result<Vec<IpAddr>>,
) -> Result<Vec<NodeUrls>, ResolveError> {
    match nodes {
        NodeSource::Listed(listed) => {
            for node in listed {
                let host = host_of(&node.data);
                let unresolved = |why: String| ResolveError::Unresolved {
                    host: host.to_owned(),
                    why,
                };
                if lookup(host)
                    .map_err(|error| unresolved(error.to_string()))?
                    .is_empty()
                {
                    return Err(unresolved("no address".to_owned()));
                }
            }
            Ok(listed.clone())
        }
        NodeSource::Named {
            name,
            data_port,
            control_port,
            ops_port,
            http_port,
        } => {
            let mut addresses = lookup(name).map_err(|error| ResolveError::Unresolved {
                host: name.clone(),
                why: error.to_string(),
            })?;
            addresses.sort();
            addresses.dedup();
            if addresses.is_empty() {
                return Err(ResolveError::NoAddresses { name: name.clone() });
            }
            Ok(addresses
                .into_iter()
                .map(|address| {
                    let host = address_in_url(address);
                    NodeUrls {
                        data: format!("http://{host}:{data_port}"),
                        control: format!("http://{host}:{control_port}"),
                        ops: format!("http://{host}:{ops_port}"),
                        http: http_port.map(|http_port| format!("http://{host}:{http_port}")),
                    }
                })
                .collect())
        }
    }
}

/// The HTTP Listener of every node, in node order; the first node that has none is named.
pub fn http_listeners(nodes: &[NodeUrls]) -> Result<Vec<String>, RemoteRefusal> {
    nodes
        .iter()
        .map(|node| {
            node.http
                .clone()
                .ok_or_else(|| RemoteRefusal::NoHttpListener(node.data.clone()))
        })
        .collect()
}

/// The addresses the system resolver gives `host`.
pub fn system_lookup(host: &str) -> std::io::Result<Vec<IpAddr>> {
    use std::net::ToSocketAddrs as _;
    Ok((host, 0)
        .to_socket_addrs()?
        .map(|address| address.ip())
        .collect())
}

#[cfg(test)]
#[path = "remote_test.rs"]
mod remote_test;

#[cfg(test)]
#[path = "remote_postgres_test.rs"]
mod remote_postgres_test;
