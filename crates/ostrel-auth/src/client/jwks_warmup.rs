use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use tokio::sync::watch;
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
/// for it: a token that arrives first fetches through the same cache. Once an issuer's keys are held they are
/// fetched again every `refresh_interval` of its cache, so no token waits on a fetch for the age of the keys.
pub struct JwksWarmup {
    targets: Vec<(String, Arc<JwksCache>)>,
}

/// A warm-up that runs. Dropping it stops it.
pub struct RunningWarmup {
    task: JoinHandle<()>,
    /// How many issuers have neither fetched their keys for the first time nor been given up.
    unwarmed: watch::Receiver<usize>,
}

/// What one task of the warm-up is doing for an issuer.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    FirstFetch,
    Refreshing,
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
        let (unwarmed_count, unwarmed) = watch::channel(self.targets.len());
        let task = tokio::spawn(async move {
            let mut tasks = JoinSet::new();
            let mut running = HashMap::new();
            for (issuer, cache) in self.targets {
                let id = tasks
                    .spawn(warm_until_fetched(
                        issuer.clone(),
                        Arc::clone(&cache),
                        clock.clone(),
                    ))
                    .id();
                running.insert(id, (issuer, cache, Phase::FirstFetch));
            }
            while let Some(ended) = tasks.join_next_with_id().await {
                let id = ended.as_ref().map_or_else(JoinError::id, |(id, ())| *id);
                let Some((issuer, cache, phase)) = running.remove(&id) else {
                    continue;
                };
                let panicked = ended.is_err_and(|failure| failure.is_panic());
                if panicked {
                    tracing::error!(%issuer, "the warm-up of an issuer's keys panicked and was given up");
                }
                if phase == Phase::FirstFetch && !panicked {
                    let first_wait = (clock.wait)(cache.refresh_interval());
                    let id = tasks
                        .spawn(refresh_forever(
                            issuer.clone(),
                            Arc::clone(&cache),
                            clock.clone(),
                            first_wait,
                        ))
                        .id();
                    running.insert(id, (issuer, cache, Phase::Refreshing));
                }
                if phase == Phase::FirstFetch {
                    unwarmed_count.send_modify(|count| *count -= 1);
                }
            }
        });
        RunningWarmup { task, unwarmed }
    }
}

impl RunningWarmup {
    /// Completes when every issuer's keys are fetched for the first time or its warm-up was given up. The warm-up
    /// goes on refreshing the keys.
    pub async fn finished(&self) {
        let mut unwarmed = self.unwarmed.clone();
        let _settled = unwarmed.wait_for(|count| *count == 0).await;
    }

    /// Ends the task, wherever it waits, and completes once it has ended.
    pub async fn stop(mut self) {
        self.task.abort();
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

/// Fetches the keys again each `refresh_interval`, from the instant `first_wait` ends. A fetch that fails leaves
/// the keys held and is retried after the waits of the first fetch.
async fn refresh_forever(
    issuer: String,
    cache: Arc<JwksCache>,
    clock: WarmupClock,
    first_wait: Wait,
) {
    let _renewing = cache.refreshed_in_background();
    first_wait.await;
    loop {
        let mut wait = FIRST_WARMUP_WAIT;
        while let Err(error) = cache.refresh((clock.wall_now)()).await {
            tracing::warn!(%issuer, %error, ?wait, "the keys of an issuer could not be refreshed; the keys held stay in use");
            (clock.wait)(wait).await;
            wait = (wait * 2).min(MAX_WARMUP_WAIT);
        }
        (clock.wait)(cache.refresh_interval()).await;
    }
}

#[cfg(test)]
#[path = "jwks_warmup_test.rs"]
mod jwks_warmup_test;
