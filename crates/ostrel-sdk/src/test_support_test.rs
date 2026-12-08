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

/// A future that never completes and never leaves the runtime idle: it spins, as a loop with a bug does.
async fn spinning() {
    loop {
        tokio::task::yield_now().await;
    }
}

#[tokio::test(start_paused = true)]
async fn a_wait_that_spins_fails_at_the_real_time_bound_with_what_it_waited_for() {
    let spinner = tokio::spawn(within(
        Duration::from_millis(50),
        "the spinning future",
        spinning(),
    ));

    let ended = spinner
        .await
        .expect_err("a spinning wait fails at its bound");

    let message = *ended
        .into_panic()
        .downcast::<String>()
        .expect("the failure says what it waited for");
    assert_eq!(
        message,
        "the spinning future did not end within 50ms of real time"
    );
}

#[tokio::test(start_paused = true)]
async fn a_wait_that_ends_before_the_bound_answers_its_value() {
    assert_eq!(within_real_time("an answer", async { 7 }).await, 7);
}
