//! What a responder tells the node about how an attempt ended.
//!
//! The details a responder sends are fixed text of this runtime, never what a handler said: a stack trace or
//! a database error must not reach a caller, so what went wrong is logged where the responder runs and the
//! node is told only which kind of failure it was.

use ostrel_gateway_proto::identifiers::AttemptRef;
use ostrel_gateway_proto::ostrel::gateway::v1 as wire;
use ostrel_gateway_proto::ostrel::gateway::v1::result::Result as Answer;

use crate::responder::frames::wire_attempt;
use crate::responder::handlers::{DeclaredReply, Handled};
use ostrel_gateway_proto::detail_code::UNDECLARED_ERROR;

/// The detail code of an attempt the responder stopped for outliving its drain timeout.
const DRAIN_TIMEOUT: &str = "DRAIN_TIMEOUT";

/// How an attempt ended, ready to be reported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Reported {
    Response(Vec<u8>),
    Declared(DeclaredReply),
    Cancelled,
    Failed(Failed),
}

/// Why an attempt ended `RESPONDER_FAILED`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Failed {
    Panicked,
    Undeclared,
    DrainTimeout,
    NoHandler,
    UnreadableInvocation,
    UnknownRegistration,
    WrongPattern,
}

impl Failed {
    pub(crate) fn detail(self) -> &'static str {
        match self {
            Self::Panicked => "the handler panicked",
            Self::Undeclared => "the handler failed with an error the op does not declare",
            Self::DrainTimeout => "the responder stopped before the handler finished",
            Self::NoHandler => "the responder serves no handler for the op",
            Self::UnreadableInvocation => "the responder cannot read the invocation",
            Self::UnknownRegistration => "the responder holds no registration of the invocation",
            Self::WrongPattern => {
                "the handler of the op serves another exchange pattern than the invocation"
            }
        }
    }

    pub(crate) fn detail_code(self) -> &'static str {
        match self {
            Self::Undeclared => UNDECLARED_ERROR,
            Self::DrainTimeout => DRAIN_TIMEOUT,
            Self::Panicked
            | Self::NoHandler
            | Self::UnreadableInvocation
            | Self::UnknownRegistration
            | Self::WrongPattern => "",
        }
    }
}

impl Reported {
    pub(crate) fn of(handled: Handled) -> Self {
        match handled {
            Handled::Response(payload) => Self::Response(payload),
            Handled::Declared(reply) => Self::Declared(reply),
            Handled::Undeclared { description: _ } => Self::Failed(Failed::Undeclared),
            Handled::Cancelled => Self::Cancelled,
        }
    }

    pub(crate) fn to_wire(&self, attempt: &AttemptRef) -> wire::Result {
        let answer = match self {
            Self::Response(payload) => Answer::Payload(payload.clone()),
            Self::Declared(reply) => Answer::AppError(wire::AppError {
                r#type: reply.type_name().to_owned(),
                payload: reply.payload().to_vec(),
                retryable: reply.is_retryable(),
                message: reply.message().to_owned(),
            }),
            Self::Cancelled => Answer::Cancelled(wire::CancelAck {}),
            Self::Failed(failed) => Answer::Failure(wire::Failure {
                detail: failed.detail().to_owned(),
                detail_code: failed.detail_code().to_owned(),
            }),
        };
        wire::Result {
            r#ref: Some(wire_attempt(attempt)),
            result: Some(answer),
        }
    }
}

#[cfg(test)]
#[path = "reported_test.rs"]
mod reported_test;
