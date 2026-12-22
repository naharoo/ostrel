//! The config file of one node of a test cluster.

use std::time::Duration;

use crate::config_options::ConfigOptions;
use crate::ports::Ports;

/// The environment variable the node reads its Redis URL from.
pub const REDIS_URL_VAR: &str = "OSTREL_E2E_REDIS_URL";
/// The environment variable the node reads its signing keys from.
pub const SIGNING_KEYS_VAR: &str = "OSTREL_E2E_SIGNING_KEYS";

/// The audience the control port of a test cluster accepts.
pub const CONTROL_AUDIENCE: &str = "ostrel-control";

/// The client every test cluster registers, with the secret [`CLIENT_SECRET`].
pub const CLIENT_ID: &str = "e2e-client";
/// The secret of [`CLIENT_ID`], whose argon2id hash the config holds.
pub const CLIENT_SECRET: &str = "e2e-secret";
/// The argon2id hash of [`CLIENT_SECRET`].
pub const CLIENT_SECRET_HASH: &str = "$argon2id$v=19$m=19456,t=2,p=1$nXNwLb2jwrqTjKJlVYpJ5w$+8RxEdQP+ksp0TJQe+ZHyBnUtmb7etr8l+b4LNSbisY";

/// The signing keys a cluster starts with: one active key, so that a token any node issues, every node
/// accepts.
pub fn signing_keys() -> String {
    ConfigOptions::default().signing_keys_json()
}

/// A lease no delay of a machine reaches: a scenario whose subject is a lease sets its own and crosses it on
/// the manual clock.
pub const LEASE_NO_DELAY_REACHES: Duration = Duration::from_hours(3);
/// A heartbeat no delay of a machine reaches: a scenario that needs heartbeats to flow says so and sets one.
pub const HEARTBEAT_NO_DELAY_REACHES: Duration = Duration::from_mins(5);
/// A dispatch or claim grace no delay of a machine reaches.
pub const GRACE_NO_DELAY_REACHES: Duration = Duration::from_hours(1);

/// Every interval a test shrinks, so that no scenario waits for a production timescale, except the ones a
/// stall of the machine could cross (lease, heartbeat, dispatch and claim grace), which are out of reach. The
/// ratios the spec requires between them hold: a heartbeat is at most a third of a lease.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timing {
    pub heartbeat_interval: Duration,
    pub lease_ttl: Duration,
    pub reaper_interval: Duration,
    pub poll_interval: Duration,
    pub contracts_poll_interval: Duration,
    pub dispatch_grace: Duration,
    pub claim_grace: Duration,
    pub drain_timeout: Duration,
    pub stream_drain_grace: Duration,
    pub shutdown_grace: Duration,
    pub ready_grace: Duration,
    pub sweep_interval: Duration,
    pub invoke_keepalive_interval: Duration,
    /// Unset leaves the config's own interval.
    pub wait_recheck_interval: Option<Duration>,
    /// Unset holds a stopping attempt until its handler ends.
    pub stop_grace: Option<Duration>,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            heartbeat_interval: HEARTBEAT_NO_DELAY_REACHES,
            lease_ttl: LEASE_NO_DELAY_REACHES,
            reaper_interval: Duration::from_secs(1),
            poll_interval: Duration::from_millis(250),
            contracts_poll_interval: Duration::from_secs(1),
            dispatch_grace: GRACE_NO_DELAY_REACHES,
            claim_grace: GRACE_NO_DELAY_REACHES,
            drain_timeout: Duration::from_secs(8),
            stream_drain_grace: Duration::from_secs(1),
            shutdown_grace: Duration::from_secs(1),
            ready_grace: Duration::ZERO,
            sweep_interval: Duration::from_secs(1),
            invoke_keepalive_interval: Duration::from_secs(2),
            wait_recheck_interval: None,
            stop_grace: None,
        }
    }
}

/// What one node's config file says.
#[derive(Debug, Clone)]
pub struct NodeConfig {
    pub cluster_name: String,
    pub ports: Ports,
    pub timing: Timing,
    /// The JWKS endpoint and issuer name of the control port's token issuer.
    pub control_issuer: String,
    pub control_jwks_uri: String,
    pub extra: Extra,
}

/// Settings a scenario adds to the common config.
#[derive(Debug, Clone, Default)]
pub struct Extra {
    /// The typed options: clients, authz, tokens, keys, federation, control principals and limits.
    pub options: ConfigOptions,
    /// Lines appended under `auth:` after the common keys, indented by two spaces already.
    pub auth_lines: Vec<String>,
    /// Whole top-level sections appended at the end of the file.
    pub sections: Vec<String>,
    /// The labels the node's one data listener exposes; empty leaves the listener on its default label.
    pub listener_expose: Vec<String>,
    /// How many streams one connection to the node's data listener may carry at once; unset leaves the listener's
    /// default.
    pub listener_max_concurrent_streams: Option<u32>,
    /// How many connections the node's one data listener keeps open at once; unset leaves the listener's default.
    pub listener_max_connections: Option<u32>,
    /// Whether the node's one data listener accepts user tokens; unset leaves the listener's default.
    pub listener_accept_user_auth: Option<bool>,
    /// Whether the node's one data listener requires a client token; unset leaves the listener's default.
    pub listener_require_client_auth: Option<bool>,
    /// The largest message the node's one data listener sends or takes; unset leaves the listener's default.
    pub listener_max_message_bytes: Option<u64>,
    /// Whether the control port also trusts the tokens the nodes issue to their clients, whose keys the control
    /// issuer then serves: a client then takes its control token with its secret.
    pub control_trusts_clients: bool,
    /// Further data listeners, each a whole entry of `listeners:` indented as such, which bind port zero; the
    /// node says which ports it took.
    pub more_listeners: Vec<String>,
    /// The `--log-level` the node starts with, where a scenario needs more than the default.
    pub log_level: Option<String>,
    /// How long a node waits for the answer of one Redis command; unset is `REDIS_COMMAND_TIMEOUT_NO_DELAY_REACHES`.
    pub redis_command_timeout: Option<Duration>,
    /// Whether each node reaches Redis through a relay of its own that the scenario can hold.
    pub redis_relay: bool,
    /// How long each chunk between a node and Redis is kept, in each direction, by the relay of the node, which
    /// a node with a latency has whether `redis_relay` is set or not: a Backend that answers slowly.
    pub redis_latency: Option<Duration>,
    /// How many command connections each node opens to Redis; unset leaves the node's default.
    pub redis_pool_size: Option<u32>,
    /// The Sentinels the nodes find their Redis primary through; unset leaves them on the one server they are given.
    pub redis_sentinels: Option<RedisSentinels>,
    /// Whether the nodes honour the arm files of a scenario that drops their notifications or holds their Backend
    /// calls; only a scenario that arms one asks.
    pub interference: bool,
    /// The file the node writes its profile to when it ends, for a node built to profile; unset takes none.
    pub profile_output: Option<std::path::PathBuf>,
    /// The endpoint of a fake key service the nodes reach through the AWS default chain; each node's credential
    /// is named by its launch, so the service counts each node as a caller of its own.
    pub kms_endpoint: Option<String>,
}

/// `backend.redis.sentinel`: the name Sentinels know the primary by, and where they are, each as `host:port`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedisSentinels {
    pub master_name: String,
    pub nodes: Vec<String>,
}

/// Long enough that no delay of a machine reaches it: no scenario has a node give up on a Backend command by the
/// clock unless it names a timeout itself.
pub const REDIS_COMMAND_TIMEOUT_NO_DELAY_REACHES: Duration = Duration::from_secs(600);

fn millis(duration: Duration) -> String {
    format!("{}ms", duration.as_millis())
}

impl NodeConfig {
    /// The entries of `auth.control.issuers`, each line ending its line: the issuer of the control tokens and, for
    /// a scenario that lets a client take its control token with its secret as the bench environment's admin
    /// client does, one that trusts the cluster's own client tokens as well. Its keys are served beside the
    /// issuer's own, because a node binds its ports itself and no node can name its own address.
    fn control_issuers(&self) -> String {
        let own = if self.extra.control_trusts_clients {
            format!(
                "      - name: clients\n        issuer: https://ostrel.e2e.invalid\n        jwks_uri: {}\n        audiences: [{}]\n        attributes:\n          subject: claims.sub\n",
                self.control_jwks_uri, self.cluster_name
            )
        } else {
            String::new()
        };
        format!(
            "      - name: e2e\n        issuer: {}\n        jwks_uri: {}\n        audiences: [{CONTROL_AUDIENCE}]\n        attributes:\n          subject: claims.sub\n{own}",
            self.control_issuer, self.control_jwks_uri
        )
    }

    pub fn render(&self) -> String {
        let Timing {
            heartbeat_interval,
            lease_ttl,
            reaper_interval,
            poll_interval,
            contracts_poll_interval,
            dispatch_grace,
            claim_grace,
            drain_timeout,
            stream_drain_grace,
            shutdown_grace,
            ready_grace,
            sweep_interval,
            invoke_keepalive_interval,
            wait_recheck_interval,
            stop_grace,
        } = self.timing;
        let Ports { data, control, ops } = self.ports;
        let mut yaml = format!(
            "\
cluster:
  name: {name}
node:
  drain_timeout: {drain}
  stream_drain_grace: {stream_drain_grace}
  shutdown_grace: {shutdown_grace}
  ready_grace: {ready_grace}
backend:
  kind: redis
  redis:
    url_env: {REDIS_URL_VAR}
{redis_lines}listeners:
  - name: internal
    kind: grpc
    bind: 127.0.0.1:{data}
{listener_lines}control:
  bind: 127.0.0.1:{control}
  ui:
    enabled: false
ops:
  bind: 127.0.0.1:{ops}
responders:
  lease_ttl: {lease}
  heartbeat_interval: {heartbeat}
housekeeping:
  reaper_interval: {reaper}
  poll_interval: {poll}
  contracts_poll_interval: {contracts}
  dispatch_grace: {dispatch}
  claim_grace: {claim}
  sweep_interval: {sweep}
  invoke_keepalive_interval: {keepalive}
{housekeeping_extra}auth:
  client:
    issuer: https://ostrel.e2e.invalid
{client_lines}  control:
    issuers:
{control_issuers}    roles:
{role_lines}  authz:
{authz_lines}",
            name = self.cluster_name,
            drain = millis(drain_timeout),
            stream_drain_grace = millis(stream_drain_grace),
            shutdown_grace = millis(shutdown_grace),
            ready_grace = millis(ready_grace),
            lease = millis(lease_ttl),
            heartbeat = millis(heartbeat_interval),
            reaper = millis(reaper_interval),
            poll = millis(poll_interval),
            contracts = millis(contracts_poll_interval),
            dispatch = millis(dispatch_grace),
            claim = millis(claim_grace),
            sweep = millis(sweep_interval),
            keepalive = millis(invoke_keepalive_interval),
            redis_lines = redis_lines(&self.extra),
            listener_lines = listener_lines(&self.extra),
            housekeeping_extra = housekeeping_extra(wait_recheck_interval, stop_grace),
            client_lines = self.extra.options.client_lines(SIGNING_KEYS_VAR),
            role_lines = self.extra.options.role_lines(),
            authz_lines = self.extra.options.authz_lines(),
            control_issuers = self.control_issuers(),
        );
        for line in &self.extra.auth_lines {
            yaml.push_str(line);
            yaml.push('\n');
        }
        yaml.push_str(&self.extra.options.defaults_section());
        yaml.push_str(&self.extra.options.caps_section());
        for line in &self.extra.sections {
            yaml.push_str(line);
            yaml.push('\n');
        }
        yaml
    }
}

/// The keys of the `backend.redis` section a scenario sets, each ending its line: the command timeout always, the
/// pool size and the Sentinels where a scenario names them.
fn redis_lines(extra: &Extra) -> String {
    let timeout = extra
        .redis_command_timeout
        .unwrap_or(REDIS_COMMAND_TIMEOUT_NO_DELAY_REACHES);
    let pool = extra
        .redis_pool_size
        .map_or_else(String::new, |size| format!("    pool_size: {size}\n"));
    let sentinels = extra
        .redis_sentinels
        .as_ref()
        .map_or_else(String::new, |sentinels| {
            format!(
                "    mode: sentinel\n    sentinel:\n      master_name: {}\n      nodes: [{}]\n",
                sentinels.master_name,
                sentinels.nodes.join(", ")
            )
        });
    format!(
        "    command_timeout: {}\n{pool}{sentinels}",
        millis(timeout)
    )
}

/// The keys of the data listener a scenario sets, each ending its line; none leaves the listener's defaults.
fn listener_lines(extra: &Extra) -> String {
    let mut lines = String::new();
    if !extra.listener_expose.is_empty() {
        lines.extend(["    expose: [", &extra.listener_expose.join(", "), "]\n"]);
    }
    if let Some(streams) = extra.listener_max_concurrent_streams {
        lines.extend([
            "    max_concurrent_streams_per_connection: ",
            &streams.to_string(),
            "\n",
        ]);
    }
    if let Some(connections) = extra.listener_max_connections {
        lines.extend(["    max_connections: ", &connections.to_string(), "\n"]);
    }
    if let Some(accept) = extra.listener_accept_user_auth {
        lines.extend(["    accept_user_auth: ", &accept.to_string(), "\n"]);
    }
    if let Some(require) = extra.listener_require_client_auth {
        lines.extend(["    require_client_auth: ", &require.to_string(), "\n"]);
    }
    if let Some(largest) = extra.listener_max_message_bytes {
        lines.extend(["    max_message_bytes: ", &largest.to_string(), "\n"]);
    }
    for listener in &extra.more_listeners {
        lines.extend([listener.as_str(), "\n"]);
    }
    lines
}

/// The housekeeping keys only a scenario that sets them writes, each already ending its line.
fn housekeeping_extra(
    wait_recheck_interval: Option<Duration>,
    stop_grace: Option<Duration>,
) -> String {
    let mut lines = String::new();
    if let Some(interval) = wait_recheck_interval {
        lines.extend(["  wait_recheck_interval: ", &millis(interval), "\n"]);
    }
    if let Some(grace) = stop_grace {
        lines.extend(["  stop_grace: ", &millis(grace), "\n"]);
    }
    lines
}

#[cfg(test)]
#[path = "node_config_test.rs"]
mod node_config_test;
