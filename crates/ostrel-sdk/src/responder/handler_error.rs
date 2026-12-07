//! What a handler returns when it does not answer with the response of its op: an error the op declares,
//! or the report that it stopped because the call was cancelled.

use crate::responder::handlers::{DeclaredReply, Handled};

/// The error a handler returns. A value of the op's error union becomes one with `.into()` or `?`, and
/// `.retryable()` and `.with_message(..)` on the union do the same while setting what they name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandlerError<E> {
    reason: Reason<E>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Reason<E> {
    Declared {
        error: E,
        retryable: bool,
        message: String,
    },
    Cancelled,
}

impl<E> HandlerError<E> {
    /// The report that the handler stopped because its call was cancelled, whatever errors the op declares.
    #[must_use]
    pub fn cancelled() -> Self {
        Self {
            reason: Reason::Cancelled,
        }
    }

    /// Vouches that the handler committed nothing, so the attempt may be tried again. A cancellation is not
    /// retried, so it stays what it is.
    #[must_use]
    pub fn retryable(mut self) -> Self {
        if let Reason::Declared { retryable, .. } = &mut self.reason {
            *retryable = true;
        }
        self
    }

    /// A human-readable message, which the node sanitizes before a caller sees it. A cancellation carries
    /// none.
    #[must_use]
    pub fn with_message(mut self, text: String) -> Self {
        if let Reason::Declared { message, .. } = &mut self.reason {
            *message = text;
        }
        self
    }

    /// How the handler ended, in the terms the runtime reports. `reply` encodes a declared error and is not
    /// asked about a cancellation.
    pub fn into_handled(self, reply: fn(&E) -> DeclaredReply) -> Handled {
        match self.reason {
            Reason::Cancelled => Handled::Cancelled,
            Reason::Declared {
                error,
                retryable,
                message,
            } => {
                let declared = reply(&error).with_message(message);
                Handled::Declared(if retryable {
                    declared.retryable()
                } else {
                    declared
                })
            }
        }
    }
}

impl<E> From<E> for HandlerError<E> {
    fn from(error: E) -> Self {
        Self {
            reason: Reason::Declared {
                error,
                retryable: false,
                message: String::new(),
            },
        }
    }
}

#[cfg(test)]
#[path = "handler_error_test.rs"]
mod handler_error_test;
