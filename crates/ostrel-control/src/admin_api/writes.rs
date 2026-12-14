//! The writes the Admin API makes: closures the node binds over its Backend, so the control port never sees the
//! Backend itself.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use ostrel_core::operator_cancel::CancelReason;
use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::gateway::v1::Outcome;

/// What a write can fail with, as the Admin API reports it. A write that failed made no change the caller can
/// count on, which the answer says and the audit record repeats.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WriteError {
    /// The write could not be made now or by this node.
    #[error("{0}")]
    Unavailable(String),
    /// The write failed for a reason a caller is not told.
    #[error("{0}")]
    Internal(String),
}

/// The answer of a write.
pub type WriteFuture<T> = Pin<Box<dyn Future<Output = Result<T, WriteError>> + Send>>;

/// One write: a command in, an answer out.
pub struct Write<Q, T> {
    call: Arc<dyn Fn(Q) -> WriteFuture<T> + Send + Sync>,
}

impl<Q, T> Clone for Write<Q, T> {
    fn clone(&self) -> Self {
        Self {
            call: Arc::clone(&self.call),
        }
    }
}

impl<Q, T> Write<Q, T> {
    /// A write the given function makes.
    pub fn new(call: impl Fn(Q) -> WriteFuture<T> + Send + Sync + 'static) -> Self {
        Self {
            call: Arc::new(call),
        }
    }

    pub(super) async fn make(&self, command: Q) -> Result<T, WriteError> {
        (self.call)(command).await
    }
}

/// The status of a call after an operator's cancel.
#[derive(Debug, Clone, PartialEq)]
pub struct CancelAnswer {
    pub call_id: CallId,
    /// The final outcome, when the call is finished; none when its attempt is stopping.
    pub outcome: Option<Outcome>,
}

/// Every write of the Admin API.
#[derive(Clone)]
pub struct AdminWrites {
    /// Cancels the call for the operator named, with the reason; none when the Backend holds no such call.
    pub cancel: Write<(CallId, String, CancelReason), Option<CancelAnswer>>,
}
