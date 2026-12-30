//! The latency a call is given by everything but its handler: the call's time less the time its handler ran, which
//! the Responder reports for each call.

use std::collections::BTreeMap;
use std::time::Duration;

/// The calls in flight the unary rows are measured at.
pub const UNARY_IN_FLIGHT: [usize; 3] = [1, 64, 256];

/// The environment variable that gives the storm another number of calls in flight than the default, so that the
/// profile of a node is a profile of one load, whichever it is.
pub const STORM_IN_FLIGHT_VARIABLE: &str = "OSTREL_BENCH_STORM_IN_FLIGHT";

/// The calls in flight of the storm: `asked`, the value of [`STORM_IN_FLIGHT_VARIABLE`], or `default` when unset.
///
/// # Errors
///
/// A value that is not a positive number.
pub fn storm_in_flight(asked: Option<&str>, default: usize) -> Result<usize, String> {
    let Some(asked) = asked else {
        return Ok(default);
    };
    match asked.parse::<usize>() {
        Ok(0) => Err(format!(
            "{STORM_IN_FLIGHT_VARIABLE} is `{asked}`: at least one call must be in flight"
        )),
        Ok(number) => Ok(number),
        Err(_not_a_number) => Err(format!(
            "{STORM_IN_FLIGHT_VARIABLE} is `{asked}`, which is not a number"
        )),
    }
}

/// Why a call has no added latency.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AddedLatencyError {
    #[error(
        "the call took {call:?}, less than the {handler:?} its handler took: the added latency is negative and is not clamped"
    )]
    NegativeAddedLatency { call: Duration, handler: Duration },
    #[error("`{0}` is not a handler time: expected `handled <order id> <nanoseconds>`")]
    NotHandled(String),
    #[error("the Responder reported the handler time of `{0}` twice")]
    Twice(String),
    #[error("the Responder reported no handler time for `{0}`")]
    NoHandlerTime(String),
}

/// The time `call` took less the time its `handler` ran.
///
/// # Errors
///
/// A call that took less than its handler.
pub fn added_latency(call: Duration, handler: Duration) -> Result<Duration, AddedLatencyError> {
    call.checked_sub(handler)
        .ok_or(AddedLatencyError::NegativeAddedLatency { call, handler })
}

/// The order and the time of the handler a line of a Responder reports.
///
/// # Errors
///
/// A line that is no handler time.
pub fn handled_of(line: &str) -> Result<(String, Duration), AddedLatencyError> {
    let refused = || AddedLatencyError::NotHandled(line.to_owned());
    let mut words = line.split_whitespace();
    match (words.next(), words.next(), words.next(), words.next()) {
        (Some("handled"), Some(order), Some(nanoseconds), None) => Ok((
            order.to_owned(),
            Duration::from_nanos(nanoseconds.parse().map_err(|_not_a_number| refused())?),
        )),
        _else => Err(refused()),
    }
}

/// The time each order's handler ran, from the lines a Responder said that report it.
///
/// # Errors
///
/// A line that is no handler time, or an order reported twice.
pub fn handler_times(lines: &[String]) -> Result<BTreeMap<String, Duration>, AddedLatencyError> {
    let mut times = BTreeMap::new();
    for line in lines {
        let (order, handler) = handled_of(line)?;
        if times.insert(order.clone(), handler).is_some() {
            return Err(AddedLatencyError::Twice(order));
        }
    }
    Ok(times)
}

/// The added latency of each call, in the order of `calls`, which are an order and the time its call took. A time
/// reported for an order that is no call of `calls` is not asked for and is ignored.
///
/// # Errors
///
/// A call whose handler reported no time, or one that took less than its handler.
pub fn added_latencies(
    calls: &[(String, Duration)],
    reported: &BTreeMap<String, Duration>,
) -> Result<Vec<Duration>, AddedLatencyError> {
    calls
        .iter()
        .map(|(order, call)| {
            let handler = reported
                .get(order)
                .ok_or_else(|| AddedLatencyError::NoHandlerTime(order.clone()))?;
            added_latency(*call, *handler)
        })
        .collect()
}

/// The names of the row of the calls `in_flight` at a time and of the row of the latency they were given.
#[must_use]
pub fn names(in_flight: usize) -> (String, String) {
    (
        format!("unary call, {in_flight} in flight"),
        format!("unary added latency, {in_flight} in flight"),
    )
}

#[cfg(test)]
#[path = "added_latency_test.rs"]
mod added_latency_test;
