use std::io;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use tokio::time::Instant;

use super::*;
use crate::test_support::within_real_time;

const BOUND: Duration = Duration::from_secs(12);

/// `connect_in_turn` within `BOUND`, which fails the test, saying what it waited for, if it hangs.
async fn in_turn<T, F, Fut>(addresses: Vec<SocketAddr>, connect: F) -> Result<T, Unwritten>
where
    F: FnMut(SocketAddr) -> Fut,
    Fut: Future<Output = io::Result<T>>,
{
    within_real_time(
        "the connection attempts",
        connect_in_turn(addresses, BOUND, connect),
    )
    .await
}

fn address(last: u8) -> SocketAddr {
    SocketAddr::from(([192, 0, 2, last], 443))
}

/// What a connection attempt to an address does: never answers, fails after `after`, or succeeds at once.
#[derive(Clone, Copy)]
enum Reach {
    Silent,
    FailsAfter(Duration),
    Answers,
}

/// A connector whose n-th attempt does what the n-th of `reaches` says, and which writes down each address it was
/// asked for and when, on the paused clock, as the time since the test began.
struct Attempts {
    started: Instant,
    asked: Arc<Mutex<Vec<(SocketAddr, Duration)>>>,
}

impl Attempts {
    fn start() -> Self {
        Self {
            started: Instant::now(),
            asked: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn connector(
        &self,
        reaches: Vec<Reach>,
    ) -> impl FnMut(SocketAddr) -> Pin<Box<dyn Future<Output = io::Result<u8>> + Send>> + use<>
    {
        let started = self.started;
        let asked = Arc::clone(&self.asked);
        move |address| {
            let at = started.elapsed();
            let mut asked = asked.lock().expect("the test's own record");
            let reach = reaches[asked.len()];
            asked.push((address, at));
            drop(asked);
            Box::pin(async move {
                match reach {
                    Reach::Silent => std::future::pending().await,
                    Reach::FailsAfter(wait) => {
                        tokio::time::sleep(wait).await;
                        Err(io::Error::from(io::ErrorKind::ConnectionRefused))
                    }
                    Reach::Answers => Ok(7),
                }
            })
        }
    }

    fn offsets(&self) -> Vec<Duration> {
        self.asked
            .lock()
            .expect("the test's own record")
            .iter()
            .map(|(_address, at)| *at)
            .collect()
    }

    fn addresses(&self) -> Vec<SocketAddr> {
        self.asked
            .lock()
            .expect("the test's own record")
            .iter()
            .map(|(address, _at)| *address)
            .collect()
    }

    fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }
}

#[tokio::test(start_paused = true)]
async fn a_silent_first_address_leaves_the_second_its_share_of_the_bound_and_not_nothing() {
    let attempts = Attempts::start();

    let connected = in_turn(
        vec![address(1), address(2)],
        attempts.connector(vec![Reach::Silent, Reach::Answers]),
    )
    .await;

    assert_eq!(connected.expect("the second address answers"), 7);
    assert_eq!(
        attempts.offsets(),
        [Duration::ZERO, Duration::from_secs(6)],
        "the silent address held the connection for its half of the bound and no longer"
    );
    assert_eq!(attempts.addresses(), [address(1), address(2)]);
}

#[tokio::test(start_paused = true)]
async fn every_address_of_a_host_that_stays_silent_has_its_share_and_the_whole_is_the_bound() {
    let attempts = Attempts::start();

    let refused = in_turn::<u8, _, _>(
        vec![address(1), address(2), address(3)],
        attempts.connector(vec![Reach::Silent, Reach::Silent, Reach::Silent]),
    )
    .await
    .expect_err("no address answers");

    assert_eq!(
        attempts.offsets(),
        [
            Duration::ZERO,
            Duration::from_secs(4),
            Duration::from_secs(8)
        ]
    );
    assert_eq!(attempts.elapsed(), BOUND);
    assert_eq!(
        refused.to_string(),
        "the request was never written: the node did not answer within its share of the bound of a connection attempt"
    );
}

#[tokio::test(start_paused = true)]
async fn an_address_that_fails_at_once_costs_the_next_none_of_its_share() {
    let attempts = Attempts::start();

    let connected = in_turn(
        vec![address(1), address(2)],
        attempts.connector(vec![Reach::FailsAfter(Duration::ZERO), Reach::Answers]),
    )
    .await;

    assert_eq!(connected.expect("the second address answers"), 7);
    assert_eq!(attempts.offsets(), [Duration::ZERO, Duration::ZERO]);
}

#[tokio::test(start_paused = true)]
async fn the_time_an_address_took_to_fail_is_taken_from_the_shares_of_those_after_it() {
    let attempts = Attempts::start();

    let refused = in_turn::<u8, _, _>(
        vec![address(1), address(2), address(3)],
        attempts.connector(vec![
            Reach::FailsAfter(Duration::from_secs(2)),
            Reach::Silent,
            Reach::Silent,
        ]),
    )
    .await
    .expect_err("no address answers");

    assert_eq!(
        attempts.offsets(),
        [
            Duration::ZERO,
            Duration::from_secs(2),
            Duration::from_secs(7)
        ],
        "of the ten seconds left, five for each of the two addresses left"
    );
    assert_eq!(attempts.elapsed(), BOUND);
    assert_eq!(
        refused.to_string(),
        "the request was never written: the node did not answer within its share of the bound of a connection attempt"
    );
}

#[tokio::test(start_paused = true)]
async fn the_last_address_that_failed_names_why_the_host_could_not_be_reached() {
    let attempts = Attempts::start();

    let refused = in_turn::<u8, _, _>(
        vec![address(1), address(2)],
        attempts.connector(vec![Reach::Silent, Reach::FailsAfter(Duration::ZERO)]),
    )
    .await
    .expect_err("no address answers");

    assert_eq!(
        refused.to_string(),
        "the request was never written: the node could not be reached: connection refused"
    );
}

#[tokio::test(start_paused = true)]
async fn the_only_address_of_a_host_has_the_whole_bound() {
    let attempts = Attempts::start();

    let refused = in_turn::<u8, _, _>(
        vec![address(1)],
        attempts.connector(vec![Reach::Silent]),
    )
    .await
    .expect_err("the address never answers");

    assert_eq!(attempts.elapsed(), BOUND);
    assert_eq!(
        refused.to_string(),
        "the request was never written: the node did not answer within its share of the bound of a connection attempt"
    );
}

#[tokio::test(start_paused = true)]
async fn an_address_that_answers_ends_the_search_and_the_rest_are_never_asked() {
    let attempts = Attempts::start();

    let connected = in_turn(
        vec![address(1), address(2), address(3)],
        attempts.connector(vec![Reach::Answers]),
    )
    .await;

    assert_eq!(connected.expect("the first address answers"), 7);
    assert_eq!(attempts.addresses(), [address(1)]);
    assert_eq!(attempts.elapsed(), Duration::ZERO);
}

#[tokio::test(start_paused = true)]
async fn a_host_that_resolves_to_no_address_is_refused_without_a_wait() {
    let attempts = Attempts::start();

    let refused = in_turn::<u8, _, _>(Vec::new(), attempts.connector(Vec::new()))
        .await
        .expect_err("there is nothing to connect to");

    assert_eq!(
        refused.to_string(),
        "the request was never written: the endpoint resolves to no address"
    );
    assert_eq!(attempts.elapsed(), Duration::ZERO);
}

/// `reach` within `BOUND` over a host that resolves to `addresses` after `resolving`, or fails with `failure`.
async fn reached<T, F, Fut>(
    resolving: Duration,
    resolved: io::Result<Vec<SocketAddr>>,
    connect: F,
) -> Result<T, Unwritten>
where
    F: FnMut(SocketAddr) -> Fut,
    Fut: Future<Output = io::Result<T>>,
{
    within_real_time(
        "the host to be reached",
        reach(
            async move {
                tokio::time::sleep(resolving).await;
                resolved
            },
            BOUND,
            connect,
        ),
    )
    .await
}

#[tokio::test(start_paused = true)]
async fn the_time_a_host_took_to_resolve_is_taken_from_the_shares_of_its_addresses() {
    let attempts = Attempts::start();

    let connected = reached(
        Duration::from_secs(6),
        Ok(vec![address(1), address(2)]),
        attempts.connector(vec![Reach::Silent, Reach::Answers]),
    )
    .await;

    assert_eq!(connected.expect("the second address answers"), 7);
    assert_eq!(
        attempts.offsets(),
        [Duration::from_secs(6), Duration::from_secs(9)],
        "of the six seconds left after the resolution, three for each of the two addresses"
    );
}

#[tokio::test(start_paused = true)]
async fn a_host_that_took_the_whole_bound_to_resolve_leaves_its_address_no_time() {
    let attempts = Attempts::start();

    let refused = reached::<u8, _, _>(
        BOUND,
        Ok(vec![address(1)]),
        attempts.connector(vec![Reach::Silent]),
    )
    .await
    .expect_err("nothing is left of the bound");

    assert_eq!(attempts.elapsed(), BOUND);
    assert_eq!(
        refused.to_string(),
        "the request was never written: the node did not answer within its share of the bound of a connection attempt"
    );
}

#[tokio::test(start_paused = true)]
async fn a_host_that_cannot_be_resolved_says_so_and_nothing_is_connected_to() {
    let attempts = Attempts::start();

    let refused = reached::<u8, _, _>(
        Duration::ZERO,
        Err(io::Error::other("no such host")),
        attempts.connector(Vec::new()),
    )
    .await
    .expect_err("the host has no address");

    assert_eq!(
        refused.to_string(),
        "the request was never written: the host could not be resolved: no such host"
    );
    assert_eq!(attempts.addresses(), []);
}
