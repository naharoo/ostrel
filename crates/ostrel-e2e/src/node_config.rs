//! The config file of one node of a test cluster.

use std::time::Duration;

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

const P256_D: &str = "vl_hWlSc_IQjocmMpRu2DpJPG07SjqFxpVwyKxMoWnc";
const P256_X: &str = "ZB0md2npgeeb7K35D6Oy_KQGIJm8n0O-dSN17ECY1g4";
const P256_Y: &str = "mDLYHogWVoDB_F8kP7DS6-JQULUDP_NCVWruFsZKxdw";

/// The signing keys every node of a cluster shares: one active key, so that a token any node issues, every
/// node accepts.
pub fn signing_keys() -> String {
    format!(
        r#"{{"keys":[{{"kid":"sk-1","status":"active","jwk":{{"kty":"EC","crv":"P-256","x":"{P256_X}","y":"{P256_Y}","d":"{P256_D}"}}}}]}}"#
    )
}

/// Every interval a test shrinks, so that no scenario waits for a production timescale. The ratios the spec
/// requires between them hold: a heartbeat is at most a third of a lease.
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
    pub sweep_interval: Duration,
    pub invoke_keepalive_interval: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            heartbeat_interval: Duration::from_secs(1),
            lease_ttl: Duration::from_secs(4),
            reaper_interval: Duration::from_secs(1),
            poll_interval: Duration::from_millis(250),
            contracts_poll_interval: Duration::from_secs(1),
            dispatch_grace: Duration::from_secs(2),
            claim_grace: Duration::from_secs(2),
            drain_timeout: Duration::from_secs(8),
            sweep_interval: Duration::from_secs(1),
            invoke_keepalive_interval: Duration::from_secs(2),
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
    /// Further clients, as YAML list items under `clients:`.
    pub extra: Extra,
}

/// Settings a scenario adds to the common config.
#[derive(Debug, Clone, Default)]
pub struct Extra {
    /// Lines appended under `auth:` after the common keys, indented by two spaces already.
    pub auth_lines: Vec<String>,
    /// Whole top-level sections appended at the end of the file.
    pub sections: Vec<String>,
}

fn millis(duration: Duration) -> String {
    format!("{}ms", duration.as_millis())
}

impl NodeConfig {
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
            sweep_interval,
            invoke_keepalive_interval,
        } = self.timing;
        let Ports { data, control, ops } = self.ports;
        let mut yaml = format!(
            "\
cluster:
  name: {name}
node:
  drain_timeout: {drain}
  stream_drain_grace: 1s
backend:
  kind: redis
  redis:
    url_env: {REDIS_URL_VAR}
listeners:
  - name: internal
    kind: grpc
    bind: 127.0.0.1:{data}
control:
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
auth:
  client:
    issuer: https://ostrel.e2e.invalid
    signing_keys_env: {SIGNING_KEYS_VAR}
    clients:
      - id: {CLIENT_ID}
        methods:
          client_secret:
            hash: '{CLIENT_SECRET_HASH}'
  control:
    issuers:
      - name: e2e
        issuer: {issuer}
        jwks_uri: {jwks}
        audiences: [{CONTROL_AUDIENCE}]
        attributes:
          subject: claims.sub
    roles:
      admin: 'true'
  authz:
    default_call: 'true'
    default_serve: 'true'
",
            name = self.cluster_name,
            drain = millis(drain_timeout),
            lease = millis(lease_ttl),
            heartbeat = millis(heartbeat_interval),
            reaper = millis(reaper_interval),
            poll = millis(poll_interval),
            contracts = millis(contracts_poll_interval),
            dispatch = millis(dispatch_grace),
            claim = millis(claim_grace),
            sweep = millis(sweep_interval),
            keepalive = millis(invoke_keepalive_interval),
            issuer = self.control_issuer,
            jwks = self.control_jwks_uri,
        );
        for line in self.extra.auth_lines.iter().chain(&self.extra.sections) {
            yaml.push_str(line);
            yaml.push('\n');
        }
        yaml
    }
}

#[cfg(test)]
#[path = "node_config_test.rs"]
mod node_config_test;
