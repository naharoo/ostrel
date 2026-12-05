//! The signals a node drains on.

use std::future::Future;
use std::io;

use tokio::signal::unix::{SignalKind, signal};

/// Resolves on the first `SIGTERM` or `SIGINT` this process is sent.
///
/// A signal it cannot listen for is never delivered: a node that stopped serving without being asked to is
/// worse than one an operator has to kill, so it is left running on the signals it can hear.
pub async fn terminated() {
    on_first_of(sigterm(), sigint()).await;
}

async fn sigterm() -> io::Result<()> {
    let mut terminate = signal(SignalKind::terminate())?;
    let _delivered = terminate.recv().await;
    Ok(())
}

async fn sigint() -> io::Result<()> {
    tokio::signal::ctrl_c().await
}

/// Resolves when either signal is delivered. A signal is a future that answers once it was delivered, or why
/// it cannot be listened for.
async fn on_first_of(
    sigterm: impl Future<Output = io::Result<()>>,
    sigint: impl Future<Output = io::Result<()>>,
) {
    tokio::select! {
        () = delivered("SIGTERM", sigterm) => {}
        () = delivered("SIGINT", sigint) => {}
    }
}

async fn delivered(name: &str, signal: impl Future<Output = io::Result<()>>) {
    if let Err(error) = signal.await {
        tracing::error!(%error, "this node cannot listen for {name} and will not drain on it");
        std::future::pending::<()>().await;
    }
}

#[cfg(test)]
#[path = "signals_test.rs"]
mod signals_test;
