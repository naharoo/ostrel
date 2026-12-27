//! The entries of a batched `wait` and what the Backend answers for each.

use ostrel_gateway_proto::identifiers::CallId;
use ostrel_values::Ts;

use super::calls::{CallState, check_time_range};
use super::moved::Moved;
use crate::{BackendError, Result};

/// How many entries one `wait` takes: a script or function that makes each entry its own step stays short enough
/// not to hold the Backend's one executor for long, and a pass over a full node's waiters is a handful of requests.
pub const WAIT_BATCH_BOUND: usize = 128;

/// One call to have wait for a responder until `until`, its `Wait` entry due at `recheck_at`, or at `until` where
/// there is none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitEntry {
    pub call: CallId,
    pub until: Ts,
    pub recheck_at: Option<Ts>,
}

impl WaitEntry {
    /// When the `Wait` entry of the call comes due.
    #[must_use]
    pub fn due(&self) -> Ts {
        self.recheck_at.unwrap_or(self.until)
    }
}

/// What one entry of a `wait` came to, the state after the entry's own step.
#[derive(Debug, Clone, PartialEq)]
#[expect(
    clippy::large_enum_variant,
    reason = "an answer is returned once and matched at once, so boxing the move would only add an allocation per entry"
)]
pub enum WaitAnswer {
    /// The call waits, its `Wait` entry renewed.
    Applied(Moved),
    /// The call was not renewed: `state` is the state it is in, none where it is unknown or expired.
    Stale { state: Option<CallState> },
    /// The end of the wait is after the call's deadline; nothing changed for this entry.
    BeyondDeadline { deadline: Ts },
}

/// Refuses a batch the Backend cannot take whatever the state of its calls: none, more than
/// [`WAIT_BATCH_BOUND`], or an entry with an end beyond the backend time range or a re-check after its end.
///
/// # Errors
///
/// [`BackendError::Invalid`] naming the refusal; nothing is written.
pub fn check_wait_batch(entries: &[WaitEntry]) -> Result<()> {
    if entries.is_empty() {
        return Err(invalid("a batch of waits holds no entry".to_owned()));
    }
    if entries.len() > WAIT_BATCH_BOUND {
        return Err(invalid(format!(
            "a batch of {} waits is above the bound of {WAIT_BATCH_BOUND}",
            entries.len()
        )));
    }
    for entry in entries {
        check_time_range(entry.until).map_err(|beyond| {
            invalid(format!(
                "the end {} of the wait of call {} is beyond the backend time range",
                beyond.at, entry.call
            ))
        })?;
        if entry.due() > entry.until {
            return Err(invalid(format!(
                "the re-check {} of call {} is after the end of its wait {}",
                entry.due(),
                entry.call,
                entry.until
            )));
        }
    }
    Ok(())
}

fn invalid(detail: String) -> BackendError {
    BackendError::Invalid { detail }
}

#[cfg(test)]
#[path = "waiting_test.rs"]
mod waiting_test;
