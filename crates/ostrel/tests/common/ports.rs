//! The ports a node says it bound, which tests that start a node on port zero read instead of guessing.

use serde_json::Value;

/// Whether `line` is a log line whose message is `msg`.
pub(crate) fn says(line: &Value, msg: &str) -> bool {
    line.get("msg").and_then(Value::as_str) == Some(msg)
}

/// The address of `port` (`ops`, `control` or `listener`) if `line` is the line a node logs when it binds it.
pub(crate) fn address_bound(line: &Value, port: &str) -> Option<std::net::SocketAddr> {
    if !says(line, "this node bound a port")
        || line.get("port").and_then(Value::as_str) != Some(port)
    {
        return None;
    }
    line.get("address")?.as_str()?.parse().ok()
}

/// The port of `port` if `line` is the line a node logs when it binds it.
pub(crate) fn port_bound(line: &Value, port: &str) -> Option<u16> {
    address_bound(line, port).map(|address| address.port())
}
