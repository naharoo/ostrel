use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use tokio::task::JoinHandle;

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

/// The key-set caches of the issuers a node trusts, to be fetched in the background.
pub struct JwksWarmup {
    targets: Vec<(String, Arc<JwksCache>)>,
}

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

    pub fn start(self, _clock: WarmupClock) -> RunningWarmup {
        RunningWarmup {
            task: tokio::spawn(async {}),
        }
    }
}

impl RunningWarmup {
    pub async fn finished(self) {
        let _ = self.task.await;
    }

    pub async fn stop(self) {
        self.task.abort();
        let _ = self.task.await;
    }
}

#[cfg(test)]
#[path = "jwks_warmup_test.rs"]
mod jwks_warmup_test;
