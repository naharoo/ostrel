//! The writes the Admin API makes: closures the node binds over its Backend, so the control port never sees the
//! Backend itself.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use ostrel_core::call_listing::CallFilter;
use ostrel_core::cancellation::CancelReason;
use ostrel_gateway_proto::identifiers::{CallId, ContractPackage, RegId};
use ostrel_gateway_proto::ostrel::gateway::v1::Outcome;
use tokio::sync::Notify;

/// What a write can fail with, as the Admin API reports it. A write that failed, other than an unconfirmed one,
/// made no change the caller can count on, which the answer says and the audit record repeats.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WriteError {
    /// The write could not be made now or by this node.
    #[error("{0}")]
    Unavailable(String),
    /// The Backend did not say whether it made the write: it may have been applied, and the caller is told to
    /// check before repeating it.
    #[error("{0}")]
    Unconfirmed(String),
    /// The write asked for more than the Backend takes, and the caller is told what and how much.
    #[error("{0}")]
    Invalid(String),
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
    /// Whether this cancel changed the call; false when the call was finished or already stopping.
    pub made: bool,
    /// The trace the call belongs to, which the audit record of the cancel carries; empty when the call has none.
    pub trace_id: String,
    /// The span of the call, which the log line of that audit record carries; empty when the call has none.
    pub span_id: String,
}

/// How many calls a bulk cancel has cancelled so far: the write raises it as it goes and the route reads it, so
/// that the record of a bulk that did not return still says how far it got.
#[derive(Debug, Clone, Default)]
pub struct BulkProgress(Arc<AtomicU64>);

impl PartialEq for BulkProgress {
    fn eq(&self, other: &Self) -> bool {
        self.cancelled() == other.cancelled()
    }
}

impl BulkProgress {
    /// The counter the write raises.
    pub fn counter(&self) -> &AtomicU64 {
        &self.0
    }

    pub(super) fn cancelled(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

/// What a bulk cancel did.
#[derive(Debug, Clone, PartialEq)]
pub struct BulkCancelled {
    /// How many calls the bulk cancelled, not how many it looked at.
    pub cancelled: u64,
    /// Whether the bulk stopped at its cap with matching calls it did not read: the operator repeats the request.
    pub more: bool,
    /// The failure that stopped the bulk before it was done, if one did.
    pub failure: Option<WriteError>,
}

/// The registration an operator removed, as far as the answer and the audit record name it.
#[derive(Debug, Clone, PartialEq)]
pub struct RemovedRegistration {
    pub reg_id: RegId,
    pub client_id: String,
    pub group: String,
    pub ops: Vec<String>,
}

/// What came of the deletion of a contract.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContractDeletion {
    /// Every revision was deleted; the last one the contract had.
    Deleted {
        revision: u32,
        /// Whether this deletion removed the revisions; false when another node had deleted the contract first.
        made: bool,
    },
    NotFound,
    /// Ops of the contract that have a live registration or a call that is not terminal.
    InUse(Vec<String>),
    /// Another node changed the contracts twice while the deletion ran.
    Conflict,
}

/// The units of work, each a write and the record of it, that the requests which asked for them do not own.
///
/// A request the client abandons is dropped by the node wherever it is awaiting; a write that was already made
/// must still be recorded, so the write and its record run in a task of their own, and the node waits for the
/// tasks before it closes the audit log.
#[derive(Clone, Default)]
pub struct WriteTasks {
    running: Arc<Running>,
}

#[derive(Default)]
struct Running {
    count: AtomicUsize,
    idle: Notify,
}

struct Registered(Arc<Running>);

impl Registered {
    fn new(running: &Arc<Running>) -> Self {
        running.count.fetch_add(1, Ordering::SeqCst);
        Self(Arc::clone(running))
    }
}

impl Drop for Registered {
    fn drop(&mut self) {
        if self.0.count.fetch_sub(1, Ordering::SeqCst) == 1 {
            self.0.idle.notify_waiters();
        }
    }
}

impl WriteTasks {
    /// Runs `work` in a task the caller's being dropped does not end, and answers what it answered; a task that
    /// panicked is answered as an internal failure.
    pub(super) async fn run(
        &self,
        work: impl Future<Output = axum::response::Response> + Send + 'static,
    ) -> axum::response::Response {
        use axum::response::IntoResponse;
        let registered = Registered::new(&self.running);
        let task = tokio::spawn(async move {
            let _registered = registered;
            work.await
        });
        match task.await {
            Ok(response) => response,
            Err(_lost) => super::response::write_problem(&WriteError::Internal(
                "the write did not finish".to_owned(),
            ))
            .into_response(),
        }
    }

    /// Completes once no task is running.
    pub async fn idle(&self) {
        loop {
            let released = self.running.idle.notified();
            tokio::pin!(released);
            released.as_mut().enable();
            if self.running.count.load(Ordering::SeqCst) == 0 {
                return;
            }
            released.await;
        }
    }
}

/// Every write of the Admin API.
#[derive(Clone)]
pub struct AdminWrites {
    /// The tasks the writes run in.
    pub tasks: WriteTasks,
    /// Cancels the call for the operator named, with the reason; none when the Backend holds no such call.
    pub cancel: Write<(CallId, String, CancelReason), Option<CancelAnswer>>,
    /// Cancels the calls the filter matches for the operator named, with the reason.
    pub cancel_matching: Write<(CallFilter, String, CancelReason, BulkProgress), BulkCancelled>,
    /// Removes the live registration, whatever Session holds it; none when no live registration has the id.
    pub remove_registration: Write<RegId, Option<RemovedRegistration>>,
    /// Deletes every revision of the contract once none of its ops is in use.
    pub delete_contract: Write<ContractPackage, ContractDeletion>,
}

#[cfg(test)]
#[path = "writes_test.rs"]
mod writes_test;
