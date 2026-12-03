use std::future::poll_fn;
use std::time::Duration;

use super::ConformanceError;
use crate::types::{Event, EventStream};

/// How long a conformance test waits for a notification before failing. Generous, because a Backend may publish
/// a notification only after the transition that caused it has returned.
pub(crate) const EVENT_WAIT: Duration = Duration::from_secs(5);

/// The next notification of a subscription, waiting up to [`EVENT_WAIT`] for it.
pub(crate) async fn next_event(events: &mut EventStream) -> Result<Event, ConformanceError> {
    let next = poll_fn(|cx| events.as_mut().poll_next(cx));
    match tokio::time::timeout(EVENT_WAIT, next).await {
        Ok(Some(event)) => Ok(event),
        Ok(None) => Err(ConformanceError::SubscriptionEnded),
        Err(_elapsed) => Err(ConformanceError::NoEvent { waited: EVENT_WAIT }),
    }
}

/// Waits for `expected`, skipping the other notifications published before it.
pub(crate) async fn await_event(
    events: &mut EventStream,
    expected: &Event,
) -> Result<(), ConformanceError> {
    while next_event(events).await? != *expected {}
    Ok(())
}

#[cfg(test)]
#[path = "events_test.rs"]
mod events_test;
