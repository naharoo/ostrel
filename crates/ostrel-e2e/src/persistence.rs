//! A request that is repeated until it is answered or the patience given to it is spent, the shape of every wait
//! of the acceptance caller on a cluster whose ports and key caches come up after the nodes do.

use std::future::Future;
use std::time::Duration;

use tokio::time::Instant;

/// How long a repeated request is given, and what passes between two attempts.
pub trait Patience {
    /// Whether no further attempt is made after the one that just failed.
    fn spent(&self) -> bool;

    /// What passes before the next attempt.
    fn pause(&self) -> impl Future<Output = ()>;
}

/// Patience on tokio's clock (the real one in a process, a paused one in a test): `within` from the first attempt, `between` each two attempts.
pub struct OnTheClock {
    started: Instant,
    within: Duration,
    between: Duration,
}

impl OnTheClock {
    pub fn starting_now(within: Duration, between: Duration) -> Self {
        Self {
            started: Instant::now(),
            within,
            between,
        }
    }
}

impl Patience for OnTheClock {
    fn spent(&self) -> bool {
        self.started.elapsed() > self.within
    }

    fn pause(&self) -> impl Future<Output = ()> {
        tokio::time::sleep(self.between)
    }
}

/// Whether an HTTP status is one a cluster that is coming up gives: a node refuses a token (401) until it has
/// fetched the keys of the issuer, and a Service that has no endpoints yet answers as a gateway (502 to 504).
/// Every other status says something about the request, and repeating the request does not change it.
pub fn warm_up_refusal(status: u16) -> bool {
    matches!(status, 401 | 502..=504)
}

/// The answer of `attempt`, made again while it fails with a failure `outlasts` says is one to wait out, or the
/// failure that is not, or the last failure once the patience is spent.
pub async fn until_answered<T, E>(
    patience: &impl Patience,
    outlasts: impl Fn(&E) -> bool,
    mut attempt: impl AsyncFnMut() -> Result<T, E>,
) -> Result<T, E> {
    loop {
        match attempt().await {
            Ok(answer) => return Ok(answer),
            Err(refused) if !outlasts(&refused) || patience.spent() => return Err(refused),
            Err(_outlasted) => patience.pause().await,
        }
    }
}

#[cfg(test)]
#[path = "persistence_test.rs"]
mod persistence_test;
