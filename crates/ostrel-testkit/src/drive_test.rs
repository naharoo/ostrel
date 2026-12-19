use ostrel_gateway_proto::identifiers::Ts;

use super::*;

const STEP: Duration = Duration::from_secs(1);

async fn passed(clock: &ManualClock, seconds: i64) {
    let until = clock.now().unix_micros() + seconds * 1_000_000;
    let reached = async {
        while clock.now().unix_micros() < until {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    assert!(
        tokio::time::timeout(Duration::from_secs(120), reached)
            .await
            .is_ok(),
        "the clock never moved {seconds}s"
    );
}

use ostrel_backend::Clock as _;

#[tokio::test(start_paused = true)]
async fn the_clock_moves_by_the_step_every_tick_until_the_future_answers() {
    let clock = ManualClock::new(Ts::UNIX_EPOCH);

    let answered = advancing(
        &clock,
        STEP,
        "five seconds",
        Duration::from_secs(60),
        async {
            passed(&clock, 5).await;
            "done"
        },
    )
    .await;

    assert_eq!(answered, Ok("done"));
    assert_eq!(clock.now().unix_micros(), 5_000_000);
}

#[tokio::test(start_paused = true)]
async fn a_future_that_never_answers_stalls_naming_what_it_waited_for() {
    let clock = ManualClock::new(Ts::UNIX_EPOCH);

    let stalled = advancing(
        &clock,
        STEP,
        "a thing that never happens",
        Duration::from_secs(2),
        std::future::pending::<()>(),
    )
    .await;

    assert_eq!(
        stalled,
        Err(DriveError::Stalled(Stalled {
            what: "a thing that never happens".to_owned(),
            after: Duration::from_secs(2),
        }))
    );
}

#[tokio::test(start_paused = true)]
async fn a_step_the_clock_cannot_take_ends_the_drive_with_the_clock_error() {
    let clock = ManualClock::new(Ts::UNIX_EPOCH);
    let by = Duration::new(1, 1);

    let ended = advancing(
        &clock,
        by,
        "anything",
        Duration::from_secs(5),
        std::future::pending::<()>(),
    )
    .await;

    assert_eq!(
        ended,
        Err(DriveError::Clock(ManualClockError::NotWholeMicroseconds {
            by
        }))
    );
}
