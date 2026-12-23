use std::sync::Arc;
use std::time::Duration;

use ostrel_auth::token_issuers::BearerToken;
use ostrel_auth::user_auth::{REFUSAL_LOG_INTERVAL, UserAuth};
use ostrel_backend::{Clock, ManualClock};
use ostrel_backend_memory::MemoryBackend;
use ostrel_core::admission::backend_confirmation::{PROBE_INTERVAL, UNCONFIRMED_ATTEMPTS_TO_OPEN};
use ostrel_core::node_clock::{NodeClock, system_time};
use ostrel_values::Ts;

use ostrel_backend::Sleep;

use clap::Parser as _;

use crate::node::start::Start;

use super::{backend_confirmation, refusal_log, steady_clock, wall_clock, warmup_clock};

struct SteppedWall {
    time: Ts,
    wall: Ts,
}

impl Clock for SteppedWall {
    fn now(&self) -> Ts {
        self.time
    }

    fn wall_now(&self) -> Ts {
        self.wall
    }

    fn sleep_until(&self, _until: Ts) -> Sleep<'_> {
        Box::pin(std::future::pending())
    }
}

fn ts(unix_micros: i64) -> Ts {
    Ts::try_from(unix_micros).unwrap()
}

async fn node_clock_on(local: &Arc<ManualClock>) -> &'static NodeClock {
    let backend = MemoryBackend::new(Arc::clone(local) as Arc<dyn Clock>);
    Box::leak(Box::new(
        NodeClock::sync(Arc::clone(local) as Arc<dyn Clock>, &backend)
            .await
            .unwrap(),
    ))
}

#[tokio::test]
async fn the_time_tokens_are_checked_against_is_the_time_of_the_nodes_injected_clock() {
    let local = Arc::new(ManualClock::new(ts(1_700_000_000_000_000)));
    let read = wall_clock(node_clock_on(&local).await);

    assert_eq!(read(), system_time(ts(1_700_000_000_000_000)));
    local.advance(Duration::from_secs(33)).unwrap();
    assert_eq!(read(), system_time(ts(1_700_000_033_000_000)));
}

#[tokio::test]
async fn the_time_tokens_are_checked_against_is_the_wall_time_of_the_nodes_clock_not_its_floored_time()
 {
    let local = Arc::new(SteppedWall {
        time: ts(1_700_000_100_000_000),
        wall: ts(1_700_000_000_000_000),
    });
    let backend = MemoryBackend::new(Arc::clone(&local) as Arc<dyn Clock>);
    let clock: &'static NodeClock = Box::leak(Box::new(
        NodeClock::sync(Arc::clone(&local) as Arc<dyn Clock>, &backend)
            .await
            .unwrap(),
    ));

    assert_eq!(wall_clock(clock)(), system_time(ts(1_700_000_000_000_000)));
}

#[tokio::test]
async fn a_warm_up_wait_ends_when_the_nodes_clock_reaches_its_instant_and_not_before() {
    let local = Arc::new(ManualClock::new(ts(1_700_000_000_000_000)));
    let clock = warmup_clock(node_clock_on(&local).await);
    let mut waiting = std::pin::pin!((clock.wait)(Duration::from_secs(5)));

    local.advance(Duration::from_secs(4)).unwrap();
    assert!(
        Future::poll(
            waiting.as_mut(),
            &mut std::task::Context::from_waker(std::task::Waker::noop())
        )
        .is_pending()
    );
    local.advance(Duration::from_secs(1)).unwrap();
    tokio::time::timeout(Duration::from_secs(30), waiting)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_warm_up_reads_the_wall_time_of_the_nodes_clock() {
    let local = Arc::new(ManualClock::new(ts(1_700_000_000_000_000)));
    let clock = warmup_clock(node_clock_on(&local).await);

    assert_eq!((clock.wall_now)(), system_time(ts(1_700_000_000_000_000)));
    local.advance(Duration::from_secs(33)).unwrap();
    assert_eq!((clock.wall_now)(), system_time(ts(1_700_000_033_000_000)));
}

/// A clock whose wall time a test steps and whose monotonic reading only moves forward.
struct Stepping {
    wall: std::sync::Mutex<Ts>,
    monotonic: std::sync::Mutex<Duration>,
}

impl Stepping {
    fn step_wall_to(&self, wall: Ts) {
        *self.wall.lock().unwrap() = wall;
    }

    fn run_for(&self, by: Duration) {
        *self.monotonic.lock().unwrap() += by;
    }
}

impl Clock for Stepping {
    fn now(&self) -> Ts {
        *self.wall.lock().unwrap()
    }

    fn wall_now(&self) -> Ts {
        *self.wall.lock().unwrap()
    }

    fn monotonic_now(&self) -> Duration {
        *self.monotonic.lock().unwrap()
    }

    fn sleep_until(&self, _until: Ts) -> Sleep<'_> {
        Box::pin(std::future::pending())
    }
}

#[tokio::test]
async fn the_reading_the_limits_are_decided_on_moves_forward_when_the_host_wall_clock_steps_back() {
    let local = Arc::new(Stepping {
        wall: std::sync::Mutex::new(ts(1_700_000_000_000_000)),
        monotonic: std::sync::Mutex::new(Duration::from_secs(5_000)),
    });
    let backend = MemoryBackend::new(Arc::clone(&local) as Arc<dyn Clock>);
    let clock: &'static NodeClock = Box::leak(Box::new(
        NodeClock::sync(Arc::clone(&local) as Arc<dyn Clock>, &backend)
            .await
            .unwrap(),
    ));
    let read = steady_clock(clock);
    let before = read();

    local.step_wall_to(ts(1_700_000_000_000_000 - 3_600_000_000));
    local.run_for(Duration::from_millis(50));

    assert_eq!(
        read().duration_since(before).ok(),
        Some(Duration::from_millis(50))
    );
}

/// What a subscriber wrote, one entry for each line.
#[derive(Clone, Default)]
struct Lines(Arc<std::sync::Mutex<Vec<String>>>);

impl Lines {
    fn all(&self) -> Vec<String> {
        self.0.lock().map_or_default(|lines| lines.clone())
    }
}

impl std::io::Write for Lines {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if let Ok(mut lines) = self.0.lock() {
            lines.push(String::from_utf8_lossy(bytes).trim_end().to_owned());
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Lines {
    type Writer = Self;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

async fn refuse(users: &UserAuth) {
    users
        .attributes(
            &BearerToken::new("garbage".to_owned()),
            std::time::SystemTime::UNIX_EPOCH,
        )
        .await
        .expect_err("a token that is no token is refused");
}

/// Time enough for an admission to be answered.
const ENOUGH: std::time::Duration = std::time::Duration::from_secs(30);

#[test]
fn a_backend_that_stopped_confirming_is_probed_once_in_the_interval_of_the_clock_it_is_given() {
    let clock = Arc::new(ManualClock::new(Ts::UNIX_EPOCH));
    let confirmation = backend_confirmation(Arc::clone(&clock) as Arc<dyn Clock>);
    for _ in 0..UNCONFIRMED_ATTEMPTS_TO_OPEN {
        confirmation.unconfirmed();
    }

    let first = confirmation.admits(ENOUGH);
    let within = confirmation.admits(ENOUGH);
    clock.advance(PROBE_INTERVAL).expect("the clock advances");
    let next = confirmation.admits(ENOUGH);
    let after_next = confirmation.admits(ENOUGH);

    assert_eq!(
        (first, within, next, after_next),
        (true, false, true, false)
    );
}

#[tokio::test]
async fn the_refusal_of_a_user_token_is_said_once_in_the_interval_of_the_clock_it_is_given() {
    let lines = Lines::default();
    let _logging = tracing::subscriber::set_default(
        tracing_subscriber::fmt()
            .with_writer(lines.clone())
            .with_ansi(false)
            .finish(),
    );
    let clock = Arc::new(ManualClock::new(Ts::UNIX_EPOCH));
    let users = UserAuth::verified(None, refusal_log(Arc::clone(&clock) as Arc<dyn Clock>));

    refuse(&users).await;
    refuse(&users).await;
    let said_before_the_interval = lines.all().len();
    clock
        .advance(
            REFUSAL_LOG_INTERVAL
                .checked_sub(Duration::from_micros(1))
                .expect("an interval"),
        )
        .expect("the clock advances");
    refuse(&users).await;
    let said_just_before_the_interval_ends = lines.all().len();
    clock
        .advance(Duration::from_micros(1))
        .expect("the clock advances");
    refuse(&users).await;

    assert_eq!(said_before_the_interval, 1, "{:?}", lines.all());
    assert_eq!(said_just_before_the_interval_ends, 1, "{:?}", lines.all());
    assert_eq!(lines.all().len(), 2, "{:?}", lines.all());
    assert!(
        lines.all()[1].contains("refusals_not_said=2"),
        "{:?}",
        lines.all()
    );
}

#[tokio::test]
async fn a_serve_start_says_the_refusal_of_a_user_token_in_the_interval_of_the_clock_it_is_given() {
    let lines = Lines::default();
    let _logging = tracing::subscriber::set_default(
        tracing_subscriber::fmt()
            .with_writer(lines.clone())
            .with_ansi(false)
            .finish(),
    );
    let clock = Arc::new(ManualClock::new(Ts::UNIX_EPOCH));
    let cli = crate::cli::Cli::try_parse_from(["ostrel", "--config", "/unused.yaml", "serve"])
        .expect("the command line parses");
    let users = Start::Serve { cli: &cli }.user_auth(None, Arc::clone(&clock) as Arc<dyn Clock>);

    refuse(&users).await;
    refuse(&users).await;
    clock
        .advance(REFUSAL_LOG_INTERVAL)
        .expect("the clock advances");
    refuse(&users).await;

    assert_eq!(lines.all().len(), 2, "{:?}", lines.all());
    assert!(
        lines.all()[1].contains("refusals_not_said=1"),
        "{:?}",
        lines.all()
    );
}
