//! The signals a node drains on.

use std::future::Future;
use std::io;
use std::pin::Pin;

use tokio::signal::unix::{SignalKind, signal};

/// What a handler that was installed answers once its signal was delivered.
type Delivery = Pin<Box<dyn Future<Output = ()>>>;

/// Installs the handlers for `SIGTERM` and `SIGINT` now, and answers a wait that resolves on the first
/// signal this process is sent.
///
/// The handlers are installed by this call and not by the first poll of the wait: a signal sent before the
/// wait is polled meets the default disposition, which ends the process undrained.
///
/// A signal it cannot listen for is never delivered: a node that stopped serving without being asked to is
/// worse than one an operator has to kill, so it is left running on the signals it can hear.
pub fn terminated() -> impl Future<Output = ()> + use<> {
    listen(&|kind| {
        let mut handler = signal(kind)?;
        Ok(Box::pin(async move {
            let _delivered = handler.recv().await;
        }))
    })
}

fn listen(
    install: &dyn Fn(SignalKind) -> io::Result<Delivery>,
) -> impl Future<Output = ()> + use<> {
    let sigterm = install(SignalKind::terminate());
    let sigint = install(SignalKind::interrupt());
    if sigterm.is_ok() && sigint.is_ok() {
        tracing::info!("this node listens for SIGTERM and SIGINT");
    }
    on_first_of(awaited(sigterm), awaited(sigint))
}

async fn awaited(installed: io::Result<Delivery>) -> io::Result<()> {
    installed?.await;
    Ok(())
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
