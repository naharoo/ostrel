//! What a handler returns when it does not answer with the response of its op: an error the op declares, an
//! error it does not, or the report that it stopped because the call was cancelled.

use crate::responder::handlers::{DeclaredReply, Handled};

/// The error a handler returns. A value of the op's error union becomes one with `.into()` or `?`, and
/// `.retryable()` and `.with_message(..)` on the union do the same while setting what they name. Any other
/// error, such as the error of a database, becomes an undeclared one with `?`: the generated union is no
/// `std::error::Error`, so no declared error is converted that way by accident.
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
    Undeclared {
        description: String,
    },
    Cancelled,
}

impl<E> HandlerError<E> {
    /// An error the op declares, which no other conversion produces: a value of the op's error union becomes
    /// one with `.into()` or `?`, which the generated union writes with this.
    #[must_use]
    pub fn declared(error: E) -> Self {
        Self {
            reason: Reason::Declared {
                error,
                retryable: false,
                message: String::new(),
            },
        }
    }

    /// An error the op does not declare, such as a database that refused a connection. The call ends
    /// `RESPONDER_FAILED`, and the caller and the node are told only that the handler failed with an error the
    /// op does not declare: the error and its causes go to the responder's own log.
    #[must_use]
    pub fn undeclared(error: impl std::error::Error + Send + Sync + 'static) -> Self {
        let mut description = error.to_string();
        let mut cause = error.source();
        while let Some(source) = cause {
            description.push_str(": ");
            description.push_str(&source.to_string());
            cause = source.source();
        }
        Self {
            reason: Reason::Undeclared { description },
        }
    }

    /// The report that the handler stopped because its call was cancelled, whatever errors the op declares.
    #[must_use]
    pub fn cancelled() -> Self {
        Self {
            reason: Reason::Cancelled,
        }
    }

    /// Vouches that the handler committed nothing, so the attempt may be tried again. A cancellation is not
    /// retried and an undeclared error carries no vouching, so both stay what they are.
    #[must_use]
    pub fn retryable(mut self) -> Self {
        if let Reason::Declared { retryable, .. } = &mut self.reason {
            *retryable = true;
        }
        self
    }

    /// A human-readable message, which the node sanitizes before a caller sees it. A cancellation and an
    /// undeclared error carry none.
    #[must_use]
    pub fn with_message(mut self, text: String) -> Self {
        if let Reason::Declared { message, .. } = &mut self.reason {
            *message = text;
        }
        self
    }

    /// How the handler ended, in the terms the runtime reports. `reply` encodes a declared error and is not
    /// asked about anything else.
    pub fn into_handled(self, reply: fn(&E) -> DeclaredReply) -> Handled {
        match self.reason {
            Reason::Cancelled => Handled::Cancelled,
            Reason::Undeclared { description } => Handled::Undeclared { description },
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

impl<D, S> From<S> for HandlerError<D>
where
    S: std::error::Error + Send + Sync + 'static,
{
    fn from(error: S) -> Self {
        Self::undeclared(error)
    }
}

#[cfg(test)]
#[path = "handler_error_test.rs"]
mod handler_error_test;
