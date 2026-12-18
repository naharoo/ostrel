//! A dev node a program runs inside itself: the clock it reads is the program's, and the ports it binds are
//! the program's to learn, because it asked the operating system for free ones.

use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;

use ostrel_backend::Clock;
use ostrel_core::sdk_support::SdkVersion;
use tokio::sync::oneshot;

use super::draws::Draws;
use super::start::Start;
use super::startup::StartStep;
use super::{DecorateBackend, StartupAbort, run};
use crate::dev::settings::DevSettings;

/// A port of a node, as it is told of to an [`Embedding`] once bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Port<'a> {
    Ops,
    Control,
    Listener(&'a str),
}

/// The addresses a node bound, which differ from its config's wherever that asked for port zero.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundPorts {
    pub ops: SocketAddr,
    pub control: Option<SocketAddr>,
    listeners: Vec<(String, SocketAddr)>,
}

impl BoundPorts {
    /// The address of the Listener the config names `name`.
    #[must_use]
    pub fn listener(&self, name: &str) -> Option<SocketAddr> {
        self.listeners
            .iter()
            .find_map(|(listener, address)| (listener == name).then_some(*address))
    }
}

/// What a program hands a node it runs inside itself, and gets back from it.
pub struct Embedding {
    clock: Arc<dyn Clock>,
    report: Option<oneshot::Sender<BoundPorts>>,
    ops: Option<SocketAddr>,
    control: Option<SocketAddr>,
    listeners: Vec<(String, SocketAddr)>,
    stop_at: Option<StartStep>,
    draws: Draws,
    decoration: Option<DecorateBackend>,
    release: Option<SdkVersion>,
}

impl Embedding {
    /// An embedding whose node reads `clock`, and the receiver that is told the bound ports once the node is
    /// ready. A node that aborts before it is ready tells nothing, and the receiver reports the sender gone.
    #[must_use]
    pub fn on(clock: Arc<dyn Clock>) -> (Self, oneshot::Receiver<BoundPorts>) {
        let (report, bound) = oneshot::channel();
        let embedding = Self {
            clock,
            report: Some(report),
            ops: None,
            control: None,
            listeners: Vec::new(),
            stop_at: None,
            draws: Draws::RANDOM,
            decoration: None,
            release: None,
        };
        (embedding, bound)
    }

    /// Has the node stop at `step` of its start, whether or not its shutdown was asked for. It is public only
    /// because the sweep over every step is an integration test, a crate of its own that no `pub(crate)` or
    /// `cfg(test)` reaches, and a feature would make `cargo nextest run -p ostrel` skip that test unseen.
    #[doc(hidden)]
    #[must_use]
    pub fn stopping_at(mut self, step: StartStep) -> Self {
        self.stop_at = Some(step);
        self
    }

    /// Has the node draw its jitter and span ids from `draws`, which a test fixes to know them.
    #[must_use]
    pub fn drawing_by(mut self, draws: Draws) -> Self {
        self.draws = draws;
        self
    }

    /// Has the node use what `decoration` makes of the Backend it opened.
    #[must_use]
    pub fn decorating(mut self, decoration: DecorateBackend) -> Self {
        self.decoration = Some(decoration);
        self
    }

    /// Has the node judge the SDKs of its callers against `release` instead of this binary's own, so that a test
    /// can present an SDK below the window of the line: the binary's release is 0.1.0, and no SDK is below that
    /// window. Only an embedded node has it, never `serve` or `dev`, and like `stopping_at` it is no feature, so
    /// that the test that uses it is not skipped unseen by `cargo nextest run -p ostrel`.
    #[must_use]
    pub fn serving_release(mut self, release: SdkVersion) -> Self {
        self.release = Some(release);
        self
    }

    pub(super) fn release(&self) -> Option<SdkVersion> {
        self.release
    }

    pub(super) fn draws(&self) -> Draws {
        self.draws
    }

    pub(super) fn stop_step(&self) -> Option<StartStep> {
        self.stop_at
    }

    #[must_use]
    pub fn clock(&self) -> Arc<dyn Clock> {
        Arc::clone(&self.clock)
    }

    pub(super) fn note(&mut self, port: Port<'_>, address: SocketAddr) {
        match port {
            Port::Ops => self.ops = Some(address),
            Port::Control => self.control = Some(address),
            Port::Listener(name) => self.listeners.push((name.to_owned(), address)),
        }
    }

    /// Tells the receiver the ports noted so far, once. A receiver that was dropped is not told.
    pub(super) fn report(&mut self) {
        let (Some(report), Some(ops)) = (self.report.take(), self.ops) else {
            return;
        };
        let bound = BoundPorts {
            ops,
            control: self.control,
            listeners: std::mem::take(&mut self.listeners),
        };
        drop(report.send(bound));
    }
}

/// Runs a dev node on `settings` until `shutdown` resolves, reading the clock of `embedding` and telling it
/// the ports once the node is ready. Unlike [`super::dev`] it prints no banner, because a program running a
/// node inside itself is not a developer who needs telling what a dev node is.
pub async fn dev_embedded(
    settings: &DevSettings,
    mut embedding: Embedding,
    shutdown: impl Future<Output = ()>,
) -> Result<(), StartupAbort> {
    let secrets = ostrel_config::SecretSource {
        env_var: &|_| None,
        read_file: &|_| Err(std::io::Error::from(std::io::ErrorKind::NotFound)),
    };
    let decoration = embedding
        .decoration
        .take()
        .unwrap_or_else(|| Box::new(|opened| opened));
    run(
        Start::Embedded {
            settings,
            embedding,
        },
        &secrets,
        decoration,
        shutdown,
    )
    .await
}

#[cfg(test)]
#[path = "embedding_test.rs"]
mod embedding_test;
