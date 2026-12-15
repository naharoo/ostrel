//! The operator's cancel of a call.
//!
//! An operator of the control plane can always cancel a call: no op's cancel rule, no Listener's exposure and no
//! scope judges it, and the call is not read first. The principal the record and the audit log keep is the
//! operator's subject.

use std::num::NonZeroU32;
use std::sync::atomic::{AtomicU64, Ordering};

use ostrel_backend::types::{CallFilter, CallSelector, CancelRequest, Made, Page, StateFilter};
use ostrel_backend::{Backend, BackendError};
use ostrel_proto::identifiers::CallId;

use crate::cancellation::{CancelReason, CancelResult};
use crate::trace_context::TraceId;

/// How many calls of a bulk cancel one listing asks for.
const PAGE_SIZE: NonZeroU32 = match NonZeroU32::new(100) {
    Some(size) => size,
    None => NonZeroU32::MIN,
};

/// How many calls one bulk cancel cancels at most.
pub(crate) const BULK_CANCEL_CAP: u64 = 1_000;

/// How many calls one bulk cancel looks at at most, whether or not its cancel changed them: a call already
/// stopping or finished costs a Backend round trip too.
const BULK_LOOKED_AT_CAP: u64 = 10_000;

/// What a bulk cancel did: how many calls it cancelled, whether it left matching calls it did not look at, and
/// the Backend failure that stopped it, if any.
#[derive(Debug)]
pub struct BulkCancel {
    /// The calls this bulk cancelled: a call it found finished, or already stopping, is not counted.
    pub cancelled: u64,
    /// Whether the bulk stopped at one of its caps, cancels made or calls looked at, with calls of the listing
    /// left unread: the operator repeats the request.
    pub more: bool,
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

    /// The id of the trace the call belongs to, which the audit record of a cancel carries: empty for a call the
    /// Backend does not hold or read, and for one whose caller sent no usable trace. A cancel of a call answers
    /// without its record, so this is read after the cancel took effect; it never decides the cancel.
    pub async fn trace_id_of(&self, call_id: CallId) -> String {
        match self.backend.call(&call_id).await {
            Ok(Some(record)) => record
                .init
                .trace
                .as_ref()
                .and_then(|trace| TraceId::from_traceparent(&trace.traceparent).ok())
                .map_or_else(String::new, |trace_id| trace_id.to_string()),
            Ok(None) | Err(_) => String::new(),
        }
    }

    /// Cancels every call the filter matches that was admitted before the bulk began, page by page, and counts
    /// the ones this bulk cancelled. A filter that names no state matches the calls still in progress. The first
    /// Backend failure stops the bulk, which says how many it had cancelled by then; a call admitted while it
    /// runs is not its call, and one that ended or was cancelled by another request in the meantime is not
    /// counted. The calls it cancels are counted in `progress` as it goes, so that whoever holds the counter
    /// knows how far a bulk got even when it does not return.
    pub async fn cancel_matching(
        &self,
        filter: CallFilter,
        by: &str,
        reason: &CancelReason,
        progress: &AtomicU64,
    ) -> BulkCancel {
        let (more, failure) = match self.cancel_pages(filter, by, reason, progress).await {
            Ok(more) => (more, None),
            Err(error) => (false, Some(error)),
        };
        BulkCancel {
            cancelled: progress.load(Ordering::SeqCst),
            more,
            failure,
        }
    }

    async fn cancel_pages(
        &self,
        filter: CallFilter,
        by: &str,
        reason: &CancelReason,
        progress: &AtomicU64,
    ) -> Result<bool, BackendError> {
        let began = self.backend.now().await?;
        let filter = CallFilter {
            state: filter.state.or(Some(StateFilter::NonTerminal)),
            ..filter
        };
        let mut after = None;
        let mut looked_at = 0_u64;
        loop {
            let page = Page {
                after,
                limit: PAGE_SIZE,
            };
            let listed = self.backend.calls(filter.clone(), page).await?;
            let mut calls = listed.items.iter().filter(|call| call.admitted_at <= began);
            while let Some(call) = calls.next() {
                looked_at += 1;
                let made_new = match self.cancel(call.call_id, by, reason).await? {
                    CancelResult::Stopping { moved, .. } | CancelResult::Finished { moved, .. } => {
                        moved.made == Made::New
                    }
                    CancelResult::NotFound => false,
                };
                let cap_reached =
                    made_new && progress.fetch_add(1, Ordering::SeqCst) + 1 == BULK_CANCEL_CAP;
                if cap_reached || looked_at == BULK_LOOKED_AT_CAP {
                    return Ok(calls.next().is_some() || listed.next.is_some());
                }
            }
            match listed.next {
                Some(next) => after = Some(next),
                None => return Ok(false),
            }
        }
    }
}

#[cfg(test)]
#[path = "operator_cancel_test.rs"]
mod operator_cancel_test;
