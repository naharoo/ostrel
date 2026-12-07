//! The ports a node says it bound, which tests that start a node on port zero read instead of guessing.

use serde_json::Value;

/// Whether `line` is a log line whose message is `msg`.
pub(crate) fn says(line: &Value, msg: &str) -> bool {
    line.get("msg").and_then(Value::as_str) == Some(msg)
}

/// The port of `port` (`ops`, `control` or `listener`) if `line` is the line a node logs when it binds it.
pub(crate) fn port_bound(line: &Value, port: &str) -> Option<u16> {
    if !says(line, "this node bound a port")
        || line.get("port").and_then(Value::as_str) != Some(port)
    {
        return None;
    }
    let address: std::net::SocketAddr = line.get("address")?.as_str()?.parse().ok()?;
    Some(address.port())
}
