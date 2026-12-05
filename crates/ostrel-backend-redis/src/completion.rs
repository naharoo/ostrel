use ostrel_backend::types::{AppErrorBlobError, AttemptResult, Completion, Next};
use ostrel_backend::{BackendError, Result};
use ostrel_proto::identifiers::AttemptRef;
use redis::Value;

use crate::error::{RedisBackendError, UnsupportedFeature};
use crate::moved::moved;
use crate::outcomes::ReportedResult;
use crate::reply::Fields;
use crate::scripts::{ScriptArgs, ScriptName};

/// Why the Redis Backend refuses a result before looking at its attempt.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum CompleteError {
    #[error("completing needs {feature}, which the Redis backend does not support yet")]
    Unsupported { feature: UnsupportedFeature },
    #[error("a result ends its attempt, so its continuation cannot be Next::Stop")]
    KeepsAttemptLive,
    #[error(transparent)]
    AppError(#[from] AppErrorBlobError),
}

impl From<CompleteError> for BackendError {
    fn from(error: CompleteError) -> Self {
        match error {
            CompleteError::Unsupported { feature } => {
                RedisBackendError::Unsupported { feature }.into()
            }
            CompleteError::KeepsAttemptLive | CompleteError::AppError(_) => Self::Invalid {
                detail: error.to_string(),
            },
        }
    }
}

/// A responder's final result for its attempt, with what it makes of the attempt worked out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Completing<'a> {
    attempt: &'a AttemptRef,
    reported: ReportedResult,
    /// What the result counts against the cache limit of a Dedup Record.
    size: u64,
}

impl<'a> Completing<'a> {
    /// The continuation is checked first, then the declared error is read from its blob.
    pub(crate) fn new(
        attempt: &'a AttemptRef,
        result: &AttemptResult,
        next: &Next,
    ) -> Result<Self, CompleteError> {
        match next {
            Next::Final => {}
            Next::Stop { .. } => return Err(CompleteError::KeepsAttemptLive),
            Next::RetryAt(_) | Next::Redeliver { .. } | Next::StopAndRetryAt(_) => {
                return Err(CompleteError::Unsupported {
                    feature: UnsupportedFeature::Retries,
                });
            }
        }
        Ok(Self {
            attempt,
            reported: ReportedResult::parse(result)?,
            size: result.size(),
        })
    }

    pub(crate) fn args(&self) -> ScriptArgs {
        self.reported
            .push_args(
                ScriptArgs::new()
                    .text(self.attempt.call_id)
                    .text(&self.attempt.branch)
                    .text(self.attempt.attempt),
            )
            .text(self.size)
    }
}

impl Completing<'_> {
    /// Reads the `complete` script's reply: `accepted` with what it moved, `already_completed` or `gone`. Without
    /// retries every accepted result is final.
    pub(crate) fn completion(&self, reply: Value) -> Result<Completion> {
        let mut reply = Fields::new(ScriptName::Complete, reply)?;
        let tag = reply.text()?;
        let completion = match tag.as_str() {
            "accepted" => Completion::Accepted {
                is_final: true,
                moved: moved(&mut reply, self.attempt.call_id)?,
            },
            "already_completed" => Completion::AlreadyCompleted,
            "gone" => Completion::Gone,
            _ => return Err(reply.unknown_tag(&tag)),
        };
        reply.finish()?;
        Ok(completion)
    }
}

#[cfg(test)]
#[path = "completion_test.rs"]
mod completion_test;
