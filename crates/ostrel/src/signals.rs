//! The signals a node drains on.

use tokio::signal::unix::{SignalKind, signal};

/// Resolves on the first `SIGTERM` or `SIGINT` this process is sent.
///
/// A process that cannot listen for them at all never drains on its own; it is left running, because a node
/// that stopped serving without draining is worse than one an operator has to kill.
pub async fn terminated() {
    let mut terminate = match signal(SignalKind::terminate()) {
        Ok(terminate) => terminate,
        Err(error) => {
            tracing::error!(%error, "this node cannot listen for SIGTERM and will not drain on its own");
            return std::future::pending().await;
        }
    };
    tokio::select! {
        _sigterm = terminate.recv() => {}
        interrupted = tokio::signal::ctrl_c() => {
            if let Err(error) = interrupted {
                tracing::error!(%error, "this node cannot listen for SIGINT");
            }
        }
    }
}

#[cfg(test)]
#[path = "signals_test.rs"]
mod signals_test;
