//! What follows the end or the stop of an attempt, as the scripts take it: the kind of continuation and, for the
//! ones that wait for a time, the time.

use ostrel_backend::types::{Next, NextError};
use ostrel_proto::identifiers::Ts;

use crate::scripts::ScriptArgs;

/// A continuation the scripts apply; `Stop` is the one whose pending outcome travels beside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Continuation {
    Final,
    /// The call backs off until the time.
    Retry(Ts),
    /// The next attempt is queued at once, until the time.
    Redeliver(Ts),
    /// The attempt stays live and the call backs off until the time.
    StopAndRetry(Ts),
    Stop,
}

impl Continuation {
    /// The continuation `next` asks for, with its time checked against the range scripts hold exactly.
    pub(crate) fn of(next: &Next) -> Result<Self, NextError> {
        next.check_range()?;
        Ok(match next {
            Next::Final => Self::Final,
            Next::Stop { .. } => Self::Stop,
            Next::RetryAt(at) => Self::Retry(*at),
            Next::Redeliver {
                queue_expires_at, ..
            } => Self::Redeliver(*queue_expires_at),
            Next::StopAndRetryAt(at) => Self::StopAndRetry(*at),
        })
    }

    /// Appends the kind and the time, empty for a kind that has none.
    pub(crate) fn push_args(self, args: ScriptArgs) -> ScriptArgs {
        match self {
            Self::Final => args.text("final").text(""),
            Self::Stop => args.text("stop").text(""),
            Self::Retry(at) => args.text("retry").text(at),
            Self::Redeliver(at) => args.text("redeliver").text(at),
            Self::StopAndRetry(at) => args.text("stop_retry").text(at),
        }
    }
}

#[cfg(test)]
#[path = "continuation_test.rs"]
mod continuation_test;
