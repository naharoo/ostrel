use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{ByteSize, Cidr, ConfigDuration, HostPort};

/// One entry of `listeners`: a data-plane Listener.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ListenerConfig {
    pub name: String,
    pub kind: ListenerKind,
    pub bind: HostPort,
    #[serde(default)]
    pub tls: Option<ListenerTls>,
    /// Visibility labels this Listener serves.
    #[serde(default = "default_expose")]
    pub expose: Vec<String>,
    #[serde(default = "enabled")]
    pub require_client_auth: bool,
    #[serde(default = "enabled")]
    pub accept_user_auth: bool,
    /// Unset means the default of the Listener kind; read it through [`ListenerConfig::serves_oauth`].
    #[serde(default)]
    pub serve_oauth: Option<bool>,
    #[serde(default = "default_max_connections")]
    pub max_connections: u32,
    #[serde(default = "default_max_concurrent_streams_per_connection")]
    pub max_concurrent_streams_per_connection: u32,
    /// The most long streams (`Invoke` and `Attach`) one user may hold open on a `grpc` Listener of one node. An
    /// `http` Listener caps a user's event streams by `http.max_event_streams_per_user` and ignores this.
    #[serde(default = "default_max_streams_per_user")]
    pub max_streams_per_user: u32,
    #[serde(default)]
    pub keepalive: KeepaliveConfig,
    /// Networks of proxies whose `X-Forwarded-For` names the client.
    #[serde(default)]
    pub trusted_proxies: Vec<Cidr>,
    /// The largest message a `grpc` Listener decodes or encodes, which holds the larger payload cap and the
    /// framing of its message. An `http` Listener limits a body by `http.max_body_bytes` and ignores this.
    #[serde(default = "default_max_message_bytes")]
    pub max_message_bytes: ByteSize,
    /// Settings of an `http` Listener; absent means their defaults.
    #[serde(default)]
    pub http: Option<HttpListenerConfig>,
}

impl ListenerConfig {
    /// Whether the OAuth token and metadata endpoints are served here: by default on `grpc` Listeners only.
    pub fn serves_oauth(&self) -> bool {
        self.serve_oauth.unwrap_or(self.kind == ListenerKind::Grpc)
    }
}

/// The visibility label of a Listener, and of an op, that sets no `expose`.
pub const DEFAULT_EXPOSE_LABEL: &str = "internal";

fn default_expose() -> Vec<String> {
    vec![DEFAULT_EXPOSE_LABEL.to_owned()]
}

const fn enabled() -> bool {
    true
}

const fn default_max_message_bytes() -> ByteSize {
    ByteSize::from_mib(32)
}

const fn default_max_connections() -> u32 {
    10_000
}

const fn default_max_concurrent_streams_per_connection() -> u32 {
    1000
}

const fn default_max_streams_per_user() -> u32 {
    64
}

config_enum! {
    pub enum ListenerKind {
        Grpc = "grpc",
        Http = "http",
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ListenerTls {
    pub cert_file: PathBuf,
    pub key_file: PathBuf,
}

/// HTTP/2 PING keepalive of a Listener.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct KeepaliveConfig {
    pub interval: ConfigDuration,
    pub timeout: ConfigDuration,
}

impl Default for KeepaliveConfig {
    fn default() -> Self {
        Self {
            interval: ConfigDuration::from_secs(20),
            timeout: ConfigDuration::from_secs(10),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct HttpListenerConfig {
    pub sse_keepalive_interval: ConfigDuration,
    /// Sync requests waiting longer are converted to async.
    pub max_sync_wait: ConfigDuration,
    /// Unset means `caps.max_request_bytes`; read it through [`HttpListenerConfig::max_body_bytes`].
    pub max_body_bytes: Option<ByteSize>,
    /// The most event streams one user may hold open on this listener of one node.
    pub max_event_streams_per_user: u32,
    /// The longest a request body may take to arrive, from the first byte the node waits for to the last.
    pub body_read_timeout: ConfigDuration,
    /// Absent means CORS is disabled.
    pub cors: Option<CorsConfig>,
}

impl HttpListenerConfig {
    pub fn max_body_bytes(&self, max_request_bytes_cap: ByteSize) -> ByteSize {
        self.max_body_bytes.unwrap_or(max_request_bytes_cap)
    }
}

impl Default for HttpListenerConfig {
    fn default() -> Self {
        Self {
            sse_keepalive_interval: ConfigDuration::from_secs(15),
            max_sync_wait: ConfigDuration::from_mins(1),
            max_body_bytes: None,
            max_event_streams_per_user: 16,
            body_read_timeout: ConfigDuration::from_mins(1),
            cors: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CorsConfig {
    pub allowed_origins: Vec<String>,
    #[serde(default)]
    pub max_age: Option<ConfigDuration>,
}

#[cfg(test)]
#[path = "listener_test.rs"]
mod listener_test;
