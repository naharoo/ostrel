//! The operator's cancel of a call.
//!
//! An operator of the control plane can always cancel a call: no op's cancel rule, no Listener's exposure and no
//! scope judges it, and the call is not read first. The principal the record and the audit log keep is the
//! operator's subject.

use std::num::NonZeroU32;

use ostrel_backend::types::{CallFilter, CallSelector, CancelRequest, Made, Page, StateFilter};
use ostrel_backend::{Backend, BackendError};
use ostrel_proto::identifiers::CallId;

pub use ostrel_backend::types::{CancelReason, CancelReasonError, CancelResult};

/// How many calls of a bulk cancel one listing asks for.
const PAGE_SIZE: NonZeroU32 = match NonZeroU32::new(100) {
    Some(size) => size,
    None => NonZeroU32::MIN,
};

/// What a bulk cancel did: how many calls it cancelled, and the Backend failure that stopped it, if any.
#[derive(Debug)]
pub struct BulkCancel {
    /// The calls this bulk cancelled: a call it found finished, or already stopping, is not counted.
    pub cancelled: u64,
    pub failure: Option<BackendError>,
}

/// The cancels the control plane makes.
pub struct OperatorCancels<'a> {
    backend: &'a dyn Backend,
}

impl<'a> OperatorCancels<'a> {
    pub fn new(backend: &'a dyn Backend) -> Self {
        Self { backend }
    }

    /// Stops the call on behalf of the operator `by`. The Backend answers as it does to every cancel: a call no
    /// attempt claimed completes `CANCELLED`, a running one is asked to stop, a finished one keeps its outcome.
    pub async fn cancel(
        &self,
        call_id: CallId,
        by: &str,
        reason: &CancelReason,
    ) -> Result<CancelResult, BackendError> {
        self.backend
            .cancel(
                CallSelector::CallId(call_id),
                CancelRequest {
                    reason: reason.as_str().to_owned(),
                    by: by.to_owned(),
                },
            )
            .await
    }

    /// Cancels every call the filter matches that was admitted before the bulk began, page by page, and counts
    /// the ones this bulk cancelled. A filter that names no state matches the calls still in progress. The first
    /// Backend failure stops the bulk, which says how many it had cancelled by then; a call admitted while it
    /// runs is not its call, and one that ended or was cancelled by another request in the meantime is not
    /// counted.
    pub async fn cancel_matching(
        &self,
        filter: CallFilter,
        by: &str,
        reason: &CancelReason,
    ) -> BulkCancel {
        let mut cancelled = 0;
        let failure = self
            .cancel_pages(filter, by, reason, &mut cancelled)
            .await
            .err();
        BulkCancel { cancelled, failure }
    }

    async fn cancel_pages(
        &self,
        filter: CallFilter,
        by: &str,
        reason: &CancelReason,
        cancelled: &mut u64,
    ) -> Result<(), BackendError> {
        let began = self.backend.now().await?;
        let filter = CallFilter {
            state: filter.state.or(Some(StateFilter::NonTerminal)),
            ..filter
        };
        let mut after = None;
        loop {
            let page = Page {
                after,
                limit: PAGE_SIZE,
            };
            let listed = self.backend.calls(filter.clone(), page).await?;
            for call in listed.items.iter().filter(|call| call.admitted_at <= began) {
                match self.cancel(call.call_id, by, reason).await? {
                    CancelResult::Stopping { moved, .. } | CancelResult::Finished { moved, .. }
                        if moved.made == Made::New =>
                    {
                        *cancelled += 1;
                    }
                    CancelResult::Stopping { .. }
                    | CancelResult::Finished { .. }
                    | CancelResult::NotFound => {}
                }
            }
            match listed.next {
                Some(next) => after = Some(next),
                None => return Ok(()),
            }
        }
    }
}

#[cfg(test)]
#[path = "operator_cancel_test.rs"]
mod operator_cancel_test;
