//! The MCP endpoint of a node: whether it is served, and what it tells a client about itself.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use axum::Router;
use ostrel_auth::control::ControlAuth;
use ostrel_config::ClusterConfig;
use ostrel_control::ClientSource;
use ostrel_control::admin_api::WallClock;
use ostrel_control::mcp::{McpParts, routes};
use ostrel_core::audit::AuditLog;
use ostrel_core::auth_failures::AuthFailures;

/// What the endpoint needs of the node that the node alone holds.
pub(super) struct Mount<'a> {
    pub(super) config: &'a ClusterConfig,
    pub(super) control_auth: Arc<ControlAuth>,
    pub(super) admin: Router,
    pub(super) bound: SocketAddr,
    pub(super) now: WallClock,
    pub(super) audit: Arc<AuditLog>,
    pub(super) failures: AuthFailures,
    pub(super) source: ClientSource,
    /// Whether people sign in, as on a node of a cluster; a dev node answers to its loopback names alone.
    pub(super) signs_in: bool,
}

fn serves(config: &ClusterConfig) -> bool {
    config.control.mcp.enabled
}

fn writes(config: &ClusterConfig) -> bool {
    config.control.mcp.allow_writes
}

/// The URL clients reach the control port at: `control.public_url`, or the address the port bound.
pub(super) fn resource_base(config: &ClusterConfig, bound: SocketAddr) -> String {
    if let Some(url) = &config.control.public_url {
        return url.trim_end_matches('/').to_owned();
    }
    let host = if bound.ip().is_unspecified() {
        IpAddr::from([127, 0, 0, 1])
    } else {
        bound.ip()
    };
    format!("http://{}", SocketAddr::new(host, bound.port()))
}

fn authorization_servers(config: &ClusterConfig) -> Vec<String> {
    config
        .auth
        .control
        .as_ref()
        .map_or_else(Vec::new, |control| {
            control
                .issuers
                .iter()
                .map(|issuer| issuer.issuer.clone())
                .collect()
        })
}

fn loopback_hosts(bound: SocketAddr) -> Vec<String> {
    let port = bound.port();
    vec![
        format!("127.0.0.1:{port}"),
        format!("localhost:{port}"),
        format!("[::1]:{port}"),
    ]
}

/// The `Host` values a node of a cluster answers to: the public one and the loopback of its port; none, which
/// is any, where the file names no public URL.
fn allowed_hosts(config: &ClusterConfig, bound: SocketAddr) -> Vec<String> {
    let Some(url) = &config.control.public_url else {
        return Vec::new();
    };
    let without_scheme = url.split_once("://").map_or(url.as_str(), |(_, rest)| rest);
    let authority = without_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or(without_scheme);
    let mut hosts = vec![authority.to_owned()];
    hosts.extend(loopback_hosts(bound));
    hosts
}

/// The endpoint's routes, when the config serves it.
pub(super) fn mcp_routes(mount: Mount<'_>) -> Option<Router> {
    let Mount {
        config,
        control_auth,
        admin,
        bound,
        now,
        audit,
        failures,
        source,
        signs_in,
    } = mount;
    if !serves(config) {
        return None;
    }
    Some(routes(McpParts {
        auth: control_auth,
        now,
        audit,
        failures,
        source,
        admin,
        allow_writes: writes(config),
        resource_base: Some(resource_base(config, bound)),
        authorization_servers: authorization_servers(config),
        allowed_hosts: if signs_in {
            allowed_hosts(config, bound)
        } else {
            loopback_hosts(bound)
        },
    }))
}

#[cfg(test)]
#[path = "mcp_mount_test.rs"]
mod mcp_mount_test;
