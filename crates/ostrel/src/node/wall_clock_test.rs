use std::sync::Arc;
use std::time::Duration;

use ostrel_backend::{Clock, ManualClock};
use ostrel_backend_memory::MemoryBackend;
use ostrel_core::node_clock::{NodeClock, system_time};
use ostrel_proto::identifiers::Ts;

use ostrel_backend::Sleep;

use super::{steady_clock, wall_clock, warmup_clock};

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
