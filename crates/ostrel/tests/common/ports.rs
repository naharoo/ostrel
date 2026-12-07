//! The ports a node says it bound, which tests that start a node on port zero read instead of guessing.

use serde_json::Value;

/// The port of `port` (`ops`, `control` or `listener`) if `line` is the line a node logs when it binds it.
pub(crate) fn port_bound(line: &Value, port: &str) -> Option<u16> {
    if line["msg"] != "this node bound a port" || line["port"] != port {
        return None;
    }
    let address: std::net::SocketAddr = line["address"].as_str()?.parse().ok()?;
    Some(address.port())
}
