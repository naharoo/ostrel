use std::sync::Arc;
use std::time::Duration;

use ostrel_backend::conformance::{FaultyBackend, InjectedFault};
use ostrel_backend::{BackendError, Clock, ManualClock};
use ostrel_proto::identifiers::Ts;

use super::*;
use crate::test_backend::{FakeBackend, FakeCall};
use crate::test_support::{BACKEND_AHEAD, LOCAL_START_MICROS, backend_clock, local_clock};

fn ts(unix_micros: i64) -> Ts {
    Ts::try_from(unix_micros).unwrap()
}

/// Whether `error` is the `NotExecuted` failure a `FaultyBackend` injects for an unavailable Backend.
fn injected_unavailable<T>(result: &Result<T, BackendError>) -> bool {
    matches!(
        result,
        Err(BackendError::NotExecuted { source })
            if source.downcast_ref::<InjectedFault>() == Some(&InjectedFault::Unavailable)
    )
}

fn micros(duration: Duration) -> i64 {
    i64::try_from(duration.as_micros()).unwrap()
}

#[tokio::test]
async fn backend_time_is_the_local_time_corrected_by_the_offset_read_at_sync() {
    let local = local_clock();
    let backend = FakeBackend::new(backend_clock());

    let clock = NodeClock::sync(Arc::clone(&local) as Arc<dyn Clock>, &backend)
        .await
        .unwrap();
    local.advance(Duration::from_secs(3)).unwrap();

    assert_eq!(
        (clock.local_now(), clock.backend_now(), backend.take_calls()),
        (
            ts(LOCAL_START_MICROS + 3_000_000),
            Ok(ts(LOCAL_START_MICROS + micros(BACKEND_AHEAD) + 3_000_000)),
            vec![FakeCall::Now],
        )
    );
}

#[tokio::test]
async fn a_backend_behind_the_node_gives_a_negative_offset() {
    let local = local_clock();
    local.advance(Duration::from_secs(7)).unwrap();
    let backend = FakeBackend::new(local_clock());

    let clock = NodeClock::sync(local, &backend).await.unwrap();

    assert_eq!(clock.backend_now(), Ok(ts(LOCAL_START_MICROS)));
}

#[tokio::test]
async fn sync_fails_with_the_backend_error_when_backend_time_cannot_be_read() {
    let backend = FaultyBackend::new(FakeBackend::new(backend_clock()));
    backend.faults().make_unavailable(1);

    let synced = NodeClock::sync(local_clock(), &backend).await;

    assert!(
        injected_unavailable(&synced),
        "{:?}",
        synced.map(|clock| clock.backend_now())
    );
}

#[tokio::test]
async fn refresh_takes_the_offset_of_the_latest_reading() {
    let local = local_clock();
    let remote = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&remote));
    let clock = NodeClock::sync(local, &backend).await.unwrap();
    remote.advance(Duration::from_secs(60)).unwrap();

    clock.refresh(&backend).await.unwrap();

    assert_eq!(
        clock.backend_now(),
        Ok(ts(LOCAL_START_MICROS + micros(BACKEND_AHEAD) + 60_000_000))
    );
}

#[tokio::test]
async fn a_failed_refresh_keeps_the_previous_offset() {
    let local = local_clock();
    let remote = backend_clock();
    let backend = FaultyBackend::new(FakeBackend::new(Arc::clone(&remote)));
    let clock = NodeClock::sync(local, &backend).await.unwrap();
    remote.advance(Duration::from_secs(60)).unwrap();
    backend.faults().make_unavailable(1);

    let refreshed = clock.refresh(&backend).await;

    assert!(injected_unavailable(&refreshed), "{refreshed:?}");
    assert_eq!(
        clock.backend_now(),
        Ok(ts(LOCAL_START_MICROS + micros(BACKEND_AHEAD)))
    );
}

#[tokio::test]
async fn backend_time_beyond_the_largest_time_is_out_of_range() {
    let local = Arc::new(ManualClock::new(Ts::UNIX_EPOCH));
    let backend = FakeBackend::new(Arc::new(ManualClock::new(ts(i64::MAX - 1))));
    let clock = NodeClock::sync(Arc::clone(&local) as Arc<dyn Clock>, &backend)
        .await
        .unwrap();
    local.advance(Duration::from_micros(2)).unwrap();

    assert_eq!(
        clock.backend_now(),
        Err(BackendTimeOutOfRange {
            local: ts(2),
            offset_micros: i64::MAX - 1,
        })
    );
}

#[tokio::test(start_paused = true)]
async fn follow_refreshes_every_interval_and_survives_a_failed_refresh() {
    let remote = backend_clock();
    let backend = FaultyBackend::new(FakeBackend::new(Arc::clone(&remote)));
    let clock = NodeClock::sync(local_clock(), &backend).await.unwrap();
    backend.inner().take_calls();
    remote.advance(Duration::from_secs(60)).unwrap();
    backend.faults().make_unavailable(1);

    let followed = tokio::time::timeout(
        BACKEND_TIME_REFRESH_INTERVAL * 2 + Duration::from_secs(5),
        clock.follow(&backend, BACKEND_TIME_REFRESH_INTERVAL),
    )
    .await;

    assert_eq!(
        followed
            .map(|_ended| ())
            .map_err(|elapsed| elapsed.to_string()),
        Err("deadline has elapsed".to_owned()),
        "follow runs until it is dropped"
    );
    assert_eq!(
        (backend.inner().take_calls(), clock.backend_now()),
        (
            vec![FakeCall::Now],
            Ok(ts(LOCAL_START_MICROS + micros(BACKEND_AHEAD) + 60_000_000)),
        ),
        "the first refresh failed without reaching the Backend; the second took the new offset"
    );
}

#[test]
fn backend_time_is_refreshed_every_ten_seconds() {
    assert_eq!(BACKEND_TIME_REFRESH_INTERVAL, Duration::from_secs(10));
}

/// The largest instant Backend time holds.
const LAST_MICROS: i64 = i64::MAX;

#[test]
fn an_instant_after_a_duration_counts_its_whole_microseconds() {
    assert_eq!(
        instant_after(ts(LOCAL_START_MICROS), Duration::from_millis(1500)),
        Some(ts(LOCAL_START_MICROS + 1_500_000))
    );
    assert_eq!(
        instant_after(ts(LOCAL_START_MICROS), Duration::from_nanos(1999)),
        Some(ts(LOCAL_START_MICROS + 1)),
        "a fraction of a microsecond is not time the Backend can hold"
    );
}

#[test]
fn an_instant_after_no_time_at_all_is_the_instant_itself() {
    assert_eq!(
        instant_after(ts(LOCAL_START_MICROS), Duration::ZERO),
        Some(ts(LOCAL_START_MICROS))
    );
}

#[test]
fn an_instant_beyond_the_backend_time_range_is_no_instant() {
    assert_eq!(
        instant_after(ts(LAST_MICROS), Duration::from_micros(1)),
        None
    );
    assert_eq!(
        instant_after(ts(LOCAL_START_MICROS), Duration::from_secs(u64::MAX)),
        None,
        "a duration whose microseconds no instant can hold reaches beyond the range too"
    );
}

#[cfg(feature = "test-clock")]
use crate::node_clock::forced_refresh::Refreshes;

/// How many polls a wait for a refresh gets before it fails, counted and not timed: a loop that yields never
/// moves a paused clock.
#[cfg(feature = "test-clock")]
const POLLS_BEFORE_FAILING: u32 = 1_000_000;

/// Returns once a forced refresh numbered `requested` was acknowledged, polling with `pause` between looks, and
/// fails naming what was last seen if it never is.
#[cfg(feature = "test-clock")]
async fn until_refreshed(refreshes: &Refreshes, requested: u64, mut pause: impl AsyncFnMut()) {
    for _ in 0..POLLS_BEFORE_FAILING {
        if refreshes.refreshed() >= requested {
            return;
        }
        pause().await;
    }
    panic!(
        "refresh {requested} was never acknowledged; the last acknowledged was {}",
        refreshes.refreshed()
    );
}

#[cfg(feature = "test-clock")]
mod forced_refresh_of_a_process {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_requested_refresh_reads_backend_time_before_the_interval_and_is_acknowledged() {
        let refreshes = Arc::new(Refreshes::new());
        let remote = backend_clock();
        let backend = FakeBackend::new(Arc::clone(&remote));
        let clock = NodeClock::sync_with(Arc::clone(&refreshes), local_clock(), &backend)
            .await
            .unwrap();
        remote.advance(Duration::from_secs(60)).unwrap();
        assert_eq!(refreshes.refreshed(), 0, "nothing was requested yet");

        let requested = refreshes.request();
        tokio::select! {
            () = clock.follow(&backend, BACKEND_TIME_REFRESH_INTERVAL) => {
                unreachable!("follow runs until it is dropped")
            }
            () = until_refreshed(&refreshes, requested, async || tokio::task::yield_now().await) => {}
        }

        assert_eq!(requested, 1);
        assert_eq!(
            clock.backend_now(),
            Ok(ts(LOCAL_START_MICROS + micros(BACKEND_AHEAD) + 60_000_000)),
            "the offset was read again without waiting an interval"
        );
    }
}

#[cfg(feature = "test-clock")]
mod forced_refresh_of_every_clock_of_a_process {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_requested_refresh_reaches_every_node_clock_of_the_process_before_it_is_acknowledged()
    {
        let refreshes = Arc::new(Refreshes::new());
        let remote = backend_clock();
        let backend = Arc::new(FakeBackend::new(Arc::clone(&remote)));
        let first = Arc::new(
            NodeClock::sync_with(Arc::clone(&refreshes), local_clock(), &*backend)
                .await
                .unwrap(),
        );
        let second = Arc::new(
            NodeClock::sync_with(Arc::clone(&refreshes), local_clock(), &*backend)
                .await
                .unwrap(),
        );
        for clock in [&first, &second] {
            let (clock, backend) = (Arc::clone(clock), Arc::clone(&backend));
            tokio::spawn(async move {
                clock.follow(&*backend, BACKEND_TIME_REFRESH_INTERVAL).await;
            });
        }
        tokio::task::yield_now().await;
        remote.advance(Duration::from_secs(60)).unwrap();

        let requested = refreshes.request();
        until_refreshed(&refreshes, requested, async || {
            tokio::task::yield_now().await;
        })
        .await;

        let moved = ts(LOCAL_START_MICROS + micros(BACKEND_AHEAD) + 60_000_000);
        assert_eq!(
            (first.backend_now(), second.backend_now()),
            (Ok(moved), Ok(moved)),
            "both clocks read Backend time again by the time the request is acknowledged"
        );
    }
}

#[cfg(feature = "test-clock")]
mod forced_refresh_that_cannot_read_backend_time {
    use super::*;
    use crate::test_backend::{FailingMethod, FakeCall};

    #[tokio::test(start_paused = true)]
    async fn a_request_is_acknowledged_only_by_a_read_that_succeeded() {
        let refreshes = Arc::new(Refreshes::new());
        let remote = backend_clock();
        let backend = Arc::new(FakeBackend::new(Arc::clone(&remote)));
        let clock = Arc::new(
            NodeClock::sync_with(Arc::clone(&refreshes), local_clock(), &*backend)
                .await
                .unwrap(),
        );
        {
            let (clock, backend) = (Arc::clone(&clock), Arc::clone(&backend));
            tokio::spawn(async move {
                clock.follow(&*backend, BACKOFF_FOREVER).await;
            });
        }
        tokio::task::yield_now().await;
        remote.advance(Duration::from_secs(60)).unwrap();
        backend.fail(FailingMethod::Now, 1);
        backend.take_calls();

        let requested = refreshes.request();
        until_refreshed(&refreshes, requested, async || {
            tokio::time::sleep(Duration::from_millis(1)).await;
        })
        .await;

        assert_eq!(
            clock.backend_now(),
            Ok(ts(LOCAL_START_MICROS + micros(BACKEND_AHEAD) + 60_000_000)),
            "the request is acknowledged once the clock has read Backend time, not when a read failed"
        );
        assert_eq!(
            backend.take_calls(),
            vec![FakeCall::Now, FakeCall::Now],
            "the failed read is followed by another one"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_forced_refresh_that_fails_is_tried_again_only_after_a_delay_each_time() {
        const FAILURES: u32 = 3;
        let refreshes = Arc::new(Refreshes::new());
        let remote = backend_clock();
        let backend = Arc::new(FakeBackend::new(Arc::clone(&remote)));
        let clock = Arc::new(
            NodeClock::sync_with(Arc::clone(&refreshes), local_clock(), &*backend)
                .await
                .unwrap(),
        );
        {
            let (clock, backend) = (Arc::clone(&clock), Arc::clone(&backend));
            tokio::spawn(async move {
                clock.follow(&*backend, BACKOFF_FOREVER).await;
            });
        }
        tokio::task::yield_now().await;
        backend.fail(FailingMethod::Now, FAILURES);
        backend.take_calls();
        let started = Instant::now();

        let requested = refreshes.request();
        until_refreshed(&refreshes, requested, async || {
            tokio::time::sleep(Duration::from_millis(1)).await;
        })
        .await;

        assert_eq!(
            started.elapsed().as_secs(),
            u64::from(FAILURES),
            "each failed read is followed by a second's wait, and the polling here adds under a second"
        );
        assert_eq!(
            backend.take_calls(),
            vec![FakeCall::Now; usize::try_from(FAILURES + 1).unwrap()]
        );
    }

    const BACKOFF_FOREVER: Duration = Duration::from_hours(24);
}

#[cfg(feature = "test-clock")]
mod offset_floor_of_a_process {
    use super::*;

    const TEN_MINUTES: Duration = Duration::from_mins(10);

    #[tokio::test]
    async fn a_raised_floor_puts_backend_time_ahead_before_any_read_of_the_backend() {
        let refreshes = Arc::new(Refreshes::new());
        let backend = FakeBackend::new(backend_clock());
        let clock = NodeClock::sync_with(Arc::clone(&refreshes), local_clock(), &backend)
            .await
            .unwrap();
        backend.take_calls();

        refreshes.raise_offset_floor(micros(TEN_MINUTES));

        assert_eq!(
            (clock.backend_now(), backend.take_calls()),
            (Ok(ts(LOCAL_START_MICROS + micros(TEN_MINUTES))), vec![])
        );
    }

    #[tokio::test]
    async fn a_floor_under_the_offset_the_clock_read_changes_nothing() {
        let refreshes = Arc::new(Refreshes::new());
        let backend = FakeBackend::new(backend_clock());
        let clock = NodeClock::sync_with(Arc::clone(&refreshes), local_clock(), &backend)
            .await
            .unwrap();

        refreshes.raise_offset_floor(micros(BACKEND_AHEAD) - 1);

        assert_eq!(
            clock.backend_now(),
            Ok(ts(LOCAL_START_MICROS + micros(BACKEND_AHEAD)))
        );
    }

    #[tokio::test]
    async fn a_floor_is_never_lowered() {
        let refreshes = Arc::new(Refreshes::new());
        let backend = FakeBackend::new(backend_clock());
        let clock = NodeClock::sync_with(Arc::clone(&refreshes), local_clock(), &backend)
            .await
            .unwrap();
        refreshes.raise_offset_floor(micros(TEN_MINUTES));

        refreshes.raise_offset_floor(micros(TEN_MINUTES) / 2);

        assert_eq!(
            clock.backend_now(),
            Ok(ts(LOCAL_START_MICROS + micros(TEN_MINUTES)))
        );
    }

    #[tokio::test]
    async fn a_read_of_the_backend_beyond_the_floor_takes_over() {
        let refreshes = Arc::new(Refreshes::new());
        let remote = backend_clock();
        let backend = FakeBackend::new(Arc::clone(&remote));
        let clock = NodeClock::sync_with(Arc::clone(&refreshes), local_clock(), &backend)
            .await
            .unwrap();
        refreshes.raise_offset_floor(micros(TEN_MINUTES));
        remote.advance(TEN_MINUTES * 2).unwrap();

        clock.refresh(&backend).await.unwrap();

        assert_eq!(
            clock.backend_now(),
            Ok(ts(LOCAL_START_MICROS
                + micros(BACKEND_AHEAD)
                + micros(TEN_MINUTES * 2)))
        );
    }
}

#[cfg(feature = "test-clock")]
mod refreshes_of_their_own {
    use super::*;

    #[tokio::test]
    async fn what_one_set_of_refreshes_is_asked_or_floored_does_not_reach_another() {
        let (asked, other) = (Arc::new(Refreshes::new()), Arc::new(Refreshes::new()));
        let backend = FakeBackend::new(backend_clock());
        let clock = NodeClock::sync_with(Arc::clone(&other), local_clock(), &backend)
            .await
            .unwrap();

        asked.raise_offset_floor(micros(Duration::from_hours(1)));
        asked.request();
        asked.request();

        assert_eq!(
            (other.request(), clock.backend_now()),
            (1, Ok(ts(LOCAL_START_MICROS + micros(BACKEND_AHEAD))),),
            "the clock of another set sees neither the floor nor the numbers of the requests"
        );
    }
}

#[cfg(feature = "test-clock")]
mod local_clock_of_a_process {
    use super::*;

    #[tokio::test]
    async fn a_node_clock_reads_the_local_clock_the_process_installed_instead_of_the_one_it_is_given()
     {
        let refreshes = Arc::new(Refreshes::new());
        let installed = local_clock();
        installed.advance(Duration::from_secs(40)).unwrap();
        refreshes.install_local_clock(Arc::clone(&installed) as Arc<dyn Clock>);
        let given = local_clock();
        let backend = FakeBackend::new(backend_clock());

        let clock = NodeClock::sync_with(Arc::clone(&refreshes), given, &backend)
            .await
            .unwrap();

        assert_eq!(clock.local_now(), ts(LOCAL_START_MICROS + 40_000_000));
        installed.advance(Duration::from_secs(2)).unwrap();
        assert_eq!(clock.local_now(), ts(LOCAL_START_MICROS + 42_000_000));
        assert_eq!(
            clock.backend_now(),
            Ok(ts(LOCAL_START_MICROS + micros(BACKEND_AHEAD) + 2_000_000))
        );
    }

    #[tokio::test]
    async fn a_node_clock_reads_the_local_clock_it_is_given_where_the_process_installed_none() {
        let refreshes = Arc::new(Refreshes::new());
        let given = local_clock();
        given.advance(Duration::from_secs(7)).unwrap();
        let backend = FakeBackend::new(backend_clock());

        let clock = NodeClock::sync_with(refreshes, Arc::clone(&given) as Arc<dyn Clock>, &backend)
            .await
            .unwrap();

        assert_eq!(clock.local_now(), ts(LOCAL_START_MICROS + 7_000_000));
    }
}

#[tokio::test(start_paused = true)]
async fn a_wait_on_a_clock_ends_when_the_clock_reaches_its_instant() {
    let clock = local_clock();
    let one_microsecond = Duration::from_micros(1);
    let after = Duration::from_secs(5);
    let waiting = wait_on(&*clock, after);
    let mut waiting = std::pin::pin!(waiting);
    let mut polled_by = std::task::Context::from_waker(std::task::Waker::noop());

    let started = waiting.as_mut().poll(&mut polled_by);
    clock.advance(after - one_microsecond).unwrap();
    let a_microsecond_short = waiting.as_mut().poll(&mut polled_by);
    clock.advance(one_microsecond).unwrap();
    let at_the_instant = waiting.as_mut().poll(&mut polled_by);

    assert_eq!(
        (started, a_microsecond_short, at_the_instant),
        (
            std::task::Poll::Pending,
            std::task::Poll::Pending,
            std::task::Poll::Ready(())
        )
    );
}

#[tokio::test(start_paused = true)]
async fn a_wait_that_would_end_past_the_largest_time_never_ends() {
    let clock = Arc::new(ManualClock::new(ts(i64::MAX - 1)));
    let waiting = wait_on(&*clock, Duration::from_secs(1));
    let mut waiting = std::pin::pin!(waiting);
    let mut polled_by = std::task::Context::from_waker(std::task::Waker::noop());

    let first = waiting.as_mut().poll(&mut polled_by);
    clock.advance(Duration::from_micros(1)).unwrap();
    let after_the_clock_moved = waiting.as_mut().poll(&mut polled_by);

    assert_eq!(
        (first, after_the_clock_moved),
        (std::task::Poll::Pending, std::task::Poll::Pending)
    );
}
