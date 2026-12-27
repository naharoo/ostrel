//! The rows of the unary benchmark: each row of calls, and beside it the row of the latency those calls were given
//! by everything but their handlers.

use std::time::Duration;

use crate::added_latency::{added_latencies, handler_times, names};
use crate::samples::{Row, summarize};

type BoxedError = Box<dyn std::error::Error + Send + Sync>;

/// A row of calls made with `in_flight` at a time, and the calls it timed.
#[derive(Debug, Clone)]
pub struct Loaded {
    pub in_flight: usize,
    pub row: Row,
    pub served: Vec<(String, Duration)>,
}

/// The rows of one at a time, which took `serial_took` over `serial`, then of each of `loaded`; each row of calls is
/// followed by the added latency of exactly the calls it timed, from the handler times in `reported`.
///
/// # Errors
///
/// A call whose handler reported no time, a line that is no handler time, or a call that took less than its handler.
pub fn unary_rows(
    serial: &[(String, Duration)],
    serial_took: Duration,
    loaded: Vec<Loaded>,
    reported: &[String],
) -> Result<Vec<Row>, BoxedError> {
    let handlers = handler_times(reported)?;
    let (serial_name, serial_added) = names(1);
    let durations: Vec<Duration> = serial.iter().map(|(_order, took)| *took).collect();
    let mut rows = vec![
        summarize(&serial_name, &durations, Some(serial_took))?.spread_over_nodes(),
        summarize(&serial_added, &added_latencies(serial, &handlers)?, None)?,
    ];
    for load in loaded {
        let (_calls, added) = names(load.in_flight);
        let latencies = added_latencies(&load.served, &handlers)?;
        rows.push(load.row);
        rows.push(summarize(&added, &latencies, None)?);
    }
    Ok(rows)
}

#[cfg(test)]
#[path = "unary_rows_test.rs"]
mod unary_rows_test;
