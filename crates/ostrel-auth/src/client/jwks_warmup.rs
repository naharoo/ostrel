use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use tokio::task::{JoinHandle, JoinSet};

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
            let mut issuers = HashMap::new();
            for (issuer, cache) in self.targets {
                let id = attempts
                    .spawn(warm_until_fetched(issuer.clone(), cache, clock.clone()))
                    .id();
                issuers.insert(id, issuer);
            }
            while let Some(ended) = attempts.join_next_with_id().await {
                if let Err(failure) = ended
                    && failure.is_panic()
                {
                    let issuer = issuers
                        .get(&failure.id())
                        .map_or("an issuer", String::as_str);
                    tracing::error!(%issuer, "the warm-up of an issuer's keys panicked and was given up");
                }
            }
        });
        RunningWarmup { task }
    }
}

impl RunningWarmup {
    /// Completes when every issuer's keys are fetched or its warm-up was given up.
    pub async fn finished(mut self) {
        self.ended().await;
    }

    /// Ends the task, wherever it waits, and completes once it has ended.
    pub async fn stop(mut self) {
        self.task.abort();
        self.ended().await;
    }

    async fn ended(&mut self) {
        if let Err(failure) = (&mut self.task).await
            && failure.is_panic()
        {
            tracing::error!("the warm-up of the issuers' keys panicked and was given up");
        }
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

#[cfg(test)]
#[path = "jwks_warmup_test.rs"]
mod jwks_warmup_test;
