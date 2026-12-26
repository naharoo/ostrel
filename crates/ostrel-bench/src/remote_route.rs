//! How the remote rig measures each benchmark it allows.

/// The way the remote rig measures one benchmark.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteRoute {
    /// The benchmark calls the Backend port in process, against the rig's Backend.
    InProcess,
    Unary,
    Storm,
    Http,
    Watch,
    Retry,
    Connections,
    Streams,
}

/// The route of `name`, or none for a name the remote rig does not measure.
#[must_use]
pub fn route_of(name: &str) -> Option<RemoteRoute> {
    match name {
        "claim" | "branches" | "waiters" | "herd" => Some(RemoteRoute::InProcess),
        "unary" => Some(RemoteRoute::Unary),
        "storm" => Some(RemoteRoute::Storm),
        "http" => Some(RemoteRoute::Http),
        "watch" => Some(RemoteRoute::Watch),
        "retry" => Some(RemoteRoute::Retry),
        "connections" => Some(RemoteRoute::Connections),
        "streams" => Some(RemoteRoute::Streams),
        _unrouted => None,
    }
}
