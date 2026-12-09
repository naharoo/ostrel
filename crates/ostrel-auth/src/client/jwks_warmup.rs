use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use tokio::task::{JoinError, JoinHandle, JoinSet};

use super::jwks_cache::JwksCache;

/// The first wait after a failed attempt; each further one doubles, up to [`MAX_WARMUP_WAIT`].
pub const FIRST_WARMUP_WAIT: Duration = Duration::from_secs(1);
pub const MAX_WARMUP_WAIT: Duration = Duration::from_secs(60);

/// A wait of the node's clock.
pub type Wait = Pin<Box<dyn Future<Output = ()> + Send>>;

/// The time a warm-up reads and waits on: the node's clock in production, a test's in tests.
#[derive(Clone)]
pub struct WarmupClock {
    pub wall_now: Arc<dyn Fn() -> SystemTime + Send + Sync>,
    pub wait: Arc<dyn Fn(Duration) -> Wait + Send + Sync>,
}

/// The key-set caches of the issuers a node trusts, fetched in the background: each on its own schedule, so an
/// issuer that does not answer holds back no other, and retried with a growing wait until it answers. Nothing waits
/// for it: a token that arrives first fetches through the same cache.
pub struct JwksWarmup {
    targets: Vec<(String, Arc<JwksCache>)>,
}

/// A warm-up that runs. Dropping it stops it.
pub struct RunningWarmup {
    task: JoinHandle<()>,
}

impl JwksWarmup {
    pub fn new(targets: Vec<(String, Arc<JwksCache>)>) -> Self {
        Self { targets }
    }

    pub fn is_empty(&self) -> bool {
        self.targets.is_empty()
    }

    /// Needs a tokio runtime.
    pub fn start(self, clock: WarmupClock) -> RunningWarmup {
        let task = tokio::spawn(async move {
            let mut attempts = JoinSet::new();
            for (issuer, cache) in self.targets {
                attempts.spawn(warm_until_fetched(issuer, cache, clock.clone()));
            }
            while let Some(ended) = attempts.join_next().await {
                resume_panic(ended);
            }
        });
        RunningWarmup { task }
    }
}

impl RunningWarmup {
    /// Completes when every issuer's keys are fetched.
    pub async fn finished(mut self) {
        resume_panic((&mut self.task).await);
    }

    /// Ends the task, wherever it waits, and completes once it has ended.
    pub async fn stop(mut self) {
        self.task.abort();
        resume_panic((&mut self.task).await);
    }
}

impl Drop for RunningWarmup {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn warm_until_fetched(issuer: String, cache: Arc<JwksCache>, clock: WarmupClock) {
    let mut wait = FIRST_WARMUP_WAIT;
    while let Err(error) = cache.warm((clock.wall_now)()).await {
        tracing::warn!(%issuer, %error, ?wait, "the keys of an issuer could not be fetched; trying again");
        (clock.wait)(wait).await;
        wait = (wait * 2).min(MAX_WARMUP_WAIT);
    }
}

/// A task that ended by being stopped is no failure; one that panicked is.
fn resume_panic(ended: Result<(), JoinError>) {
    if let Err(error) = ended
        && error.is_panic()
    {
        std::panic::resume_unwind(error.into_panic());
    }
}

#[cfg(test)]
#[path = "jwks_warmup_test.rs"]
mod jwks_warmup_test;
