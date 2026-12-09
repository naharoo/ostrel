use super::*;

use std::io::{self, Write};
use std::sync::{Arc, Mutex, PoisonError};

#[derive(Clone, Default)]
struct Sink(Arc<Mutex<Vec<u8>>>);

impl Write for Sink {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn reached() {
    tracing::info!("a callsite first reached on a thread without a logger");
}

#[test]
fn a_callsite_first_reached_on_a_thread_without_a_logger_is_still_captured_by_the_thread_that_has_one()
 {
    let sink = Sink::default();
    let writer = sink.clone();
    let _logger = set_logger(
        tracing_subscriber::fmt()
            .with_writer(move || writer.clone())
            .with_ansi(false)
            .finish(),
    );

    std::thread::spawn(reached)
        .join()
        .expect("the other thread ends");
    reached();

    let written =
        String::from_utf8_lossy(&sink.0.lock().expect("the sink is not poisoned")).into_owned();
    assert!(
        written.contains("a callsite first reached on a thread without a logger"),
        "{written}"
    );
}

#[tokio::test(start_paused = true)]
async fn an_auto_clock_sleep_moves_the_clock_to_its_instant_and_ends() {
    let clock = auto_local_clock();
    let start = clock.now();
    let until = Ts::try_from(start.unix_micros() + 2_500_000).unwrap();

    clock.sleep_until(until).await;

    assert_eq!(clock.now(), until);
}

#[tokio::test]
async fn an_auto_clock_sleep_to_an_instant_in_the_past_ends_without_moving_the_clock() {
    let clock = auto_local_clock();
    clock.advance(Duration::from_secs(5)).unwrap();
    let now = clock.now();

    clock
        .sleep_until(Ts::try_from(now.unix_micros() - 1).unwrap())
        .await;

    assert_eq!(clock.now(), now);
}

#[tokio::test(start_paused = true)]
async fn an_auto_clock_sleep_does_not_end_while_another_task_can_still_run() {
    let clock = auto_local_clock();
    let start = clock.now();
    let until = Ts::try_from(start.unix_micros() + 2_500_000).unwrap();
    let answer = async {
        tokio::task::yield_now().await;
        7
    };

    let first = tokio::select! {
        biased;
        answered = answer => Some(answered),
        () = clock.sleep_until(until) => None,
    };

    assert_eq!(first, Some(7));
    assert_eq!(clock.now(), start);
}

mod watchdog {
    use std::sync::mpsc;
    use std::time::Duration;

    use crate::test_support::Watchdog;

    const NEVER_REACHED: Duration = Duration::from_hours(1);
    const AT_ONCE: Duration = Duration::ZERO;

    #[test]
    fn a_watchdog_that_is_dropped_in_time_reports_nothing() {
        let (reports, heard) = mpsc::channel();

        drop(Watchdog::reporting_to(
            "a scenario that ends",
            NEVER_REACHED,
            move |report| reports.send(report).expect("the test listens"),
        ));

        assert_eq!(heard.recv(), Err(mpsc::RecvError));
    }

    #[test]
    fn a_watchdog_whose_bound_has_run_out_reports_what_it_watched() {
        let (reports, heard) = mpsc::channel();

        let held = Watchdog::reporting_to("a scenario that hangs", AT_ONCE, move |report| {
            reports.send(report).expect("the test listens");
        });

        assert_eq!(
            heard.recv(),
            Ok(
                "a scenario that hangs did not give its thread back within 0ns of real time"
                    .to_owned()
            )
        );
        drop(held);
    }
}
