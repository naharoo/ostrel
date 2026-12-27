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

/// The remote rig has no route for the benchmark it was asked to measure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoRoute(String);

impl std::fmt::Display for NoRoute {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "`{}` has no route on the remote rig: it is not a benchmark the rig measures",
            self.0
        )
    }
}

impl std::error::Error for NoRoute {}

/// The route of `name`, or the refusal the rig reports.
///
/// # Errors
/// [`NoRoute`] for a name the remote rig does not measure.
pub fn require_route(name: &str) -> Result<RemoteRoute, NoRoute> {
    route_of(name).ok_or_else(|| NoRoute(name.to_owned()))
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
