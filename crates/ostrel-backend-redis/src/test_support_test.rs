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
