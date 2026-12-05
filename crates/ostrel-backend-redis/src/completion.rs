use ostrel_backend::types::{AppErrorBlobError, AttemptResult, Completion, Next};
use ostrel_backend::{BackendError, Result};
use ostrel_proto::identifiers::AttemptRef;
use redis::Value;

use crate::continuation::{Continuation, ContinuationError};
use crate::moved::moved;
use crate::outcomes::ReportedResult;
use crate::reply::Fields;
use crate::scripts::{ScriptArgs, ScriptName};

/// Why the Redis Backend refuses a result before looking at its attempt.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum CompleteError {
    #[error(
        "a result ends its attempt, so its continuation cannot keep it live (Next::Stop, Next::StopAndRetryAt)"
    )]
    KeepsAttemptLive,
    #[error(transparent)]
    AppError(#[from] AppErrorBlobError),
    #[error(transparent)]
    Continuation(#[from] ContinuationError),
}

impl From<CompleteError> for BackendError {
    fn from(error: CompleteError) -> Self {
        match error {
            CompleteError::KeepsAttemptLive
            | CompleteError::AppError(_)
            | CompleteError::Continuation(_) => Self::Invalid {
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
    /// What follows the attempt when the result does not win.
    continuation: Continuation,
}

impl<'a> Completing<'a> {
    /// The continuation is checked first, then the declared error is read from its blob.
    pub(crate) fn new(
        attempt: &'a AttemptRef,
        result: &AttemptResult,
        next: &Next,
    ) -> Result<Self, CompleteError> {
        let continuation = match next {
            Next::Stop { .. } | Next::StopAndRetryAt(_) => {
                return Err(CompleteError::KeepsAttemptLive);
            }
            Next::Final | Next::RetryAt(_) | Next::Redeliver { .. } => Continuation::of(next)?,
        };
        Ok(Self {
            attempt,
            reported: ReportedResult::parse(result)?,
            size: result.size(),
            continuation,
        })
    }

    pub(crate) fn args(&self) -> ScriptArgs {
        let args = self
            .reported
            .push_args(
                ScriptArgs::new()
                    .text(self.attempt.call_id)
                    .text(&self.attempt.branch)
                    .text(self.attempt.attempt),
            )
            .text(self.size);
        self.continuation.push_args(args)
    }
}

impl Completing<'_> {
    /// Reads the `complete` script's reply: `accepted` with whether it made the call final and what it moved,
    /// `already_completed` or `gone`.
    pub(crate) fn completion(&self, reply: Value) -> Result<Completion> {
        let mut reply = Fields::new(ScriptName::Complete, reply)?;
        let tag = reply.text()?;
        let completion = match tag.as_str() {
            "accepted" => {
                let is_final = reply.text()? == "1";
                Completion::Accepted {
                    is_final,
                    moved: moved(&mut reply, self.attempt.call_id)?,
                }
            }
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
