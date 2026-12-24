use ostrel_backend::types::{Next, NextError, SpanId};
use ostrel_values::Ts;

/// What follows the end of an attempt, as a function takes it: the kind, the time it names and the span of a redelivery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Continuation {
    Final,
    Retry(Ts),
    Redeliver(Ts, SpanId),
    StopAndRetry(Ts),
    Stop,
}

impl Continuation {
    pub(crate) fn of(next: &Next) -> Result<Self, NextError> {
        next.check_range()?;
        Ok(match next {
            Next::Final => Self::Final,
            Next::Stop { .. } => Self::Stop,
            Next::RetryAt(at) => Self::Retry(*at),
            Next::Redeliver {
                queue_expires_at,
                span_id,
            } => Self::Redeliver(*queue_expires_at, *span_id),
            Next::StopAndRetryAt(at) => Self::StopAndRetry(*at),
        })
    }

    pub(crate) fn kind(self) -> &'static str {
        match self {
            Self::Final => "final",
            Self::Stop => "stop",
            Self::Retry(_) => "retry",
            Self::Redeliver(..) => "redeliver",
            Self::StopAndRetry(_) => "stop_retry",
        }
    }

    pub(crate) fn at(self) -> Option<i64> {
        match self {
            Self::Final | Self::Stop => None,
            Self::Retry(at) | Self::Redeliver(at, _) | Self::StopAndRetry(at) => {
                Some(at.unix_micros())
            }
        }
    }

    pub(crate) fn span(self) -> String {
        match self {
            Self::Redeliver(_, span_id) => span_id.to_string(),
            Self::Final | Self::Stop | Self::Retry(_) | Self::StopAndRetry(_) => String::new(),
        }
    }
}

#[cfg(test)]
#[path = "continuation_test.rs"]
mod continuation_test;
