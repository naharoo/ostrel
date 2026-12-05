//! What follows the end or the stop of an attempt, as the scripts take it: the kind of continuation and, for the
//! ones that wait for a time, the time.

use ostrel_backend::BackendError;
use ostrel_backend::types::Next;
use ostrel_proto::identifiers::Ts;

use crate::scripts::ScriptArgs;
use crate::ttl::is_within_time_range;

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

/// Why a continuation cannot be applied whatever its call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum ContinuationError {
    #[error("the time {at} of a continuation is beyond the backend time range")]
    BeyondTimeRange { at: Ts },
}

impl From<ContinuationError> for BackendError {
    fn from(error: ContinuationError) -> Self {
        Self::Invalid {
            detail: error.to_string(),
        }
    }
}

impl Continuation {
    /// The continuation `next` asks for, with its time checked against the range scripts hold exactly.
    pub(crate) fn of(next: &Next) -> Result<Self, ContinuationError> {
        let within = |at: Ts, continuation| {
            if is_within_time_range(at) {
                Ok(continuation)
            } else {
                Err(ContinuationError::BeyondTimeRange { at })
            }
        };
        match next {
            Next::Final => Ok(Self::Final),
            Next::Stop { .. } => Ok(Self::Stop),
            Next::RetryAt(at) => within(*at, Self::Retry(*at)),
            Next::Redeliver { queue_expires_at } => {
                within(*queue_expires_at, Self::Redeliver(*queue_expires_at))
            }
            Next::StopAndRetryAt(at) => within(*at, Self::StopAndRetry(*at)),
        }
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
