use ostrel_backend::Result;
use ostrel_backend::types::{
    CallSelector, CancelReason, CancelReasonError, CancelRequest, CancelResult,
};
use ostrel_gateway_proto::ostrel::gateway::v1::OutcomeCode;
use postgres_types::Type;

use crate::backend::PostgresBackend;
use crate::functions::unexpected;
use crate::listing::record_name_of;
use crate::moved::{call_id_of, finished_outcome, moved, tag_of};

fn valid_reason(request: &CancelRequest) -> Result<CancelReason> {
    CancelReason::try_from(request.reason.as_str()).map_err(|error: CancelReasonError| {
        ostrel_backend::BackendError::Invalid {
            detail: error.to_string(),
        }
    })
}

/// What `cancel_call` is told to look the call up by: the kind of selector, and the call id or the name of the
/// Dedup Record.
fn selected(selector: &CallSelector) -> (&'static str, String) {
    match selector {
        CallSelector::CallId(call_id) => ("call", call_id.to_string()),
        CallSelector::IdempotencyKey { op, scope, key } => {
            ("record", record_name_of(op, scope, key))
        }
    }
}

impl PostgresBackend {
    pub(crate) async fn cancel_call(
        &self,
        selector: &CallSelector,
        request: &CancelRequest,
    ) -> Result<CancelResult> {
        let function = "cancel_call";
        let reason = valid_reason(request)?;
        let (kind, target) = selected(selector);
        let rows = self
            .mutate(
                function,
                &[
                    (&kind, Type::TEXT),
                    (&target, Type::TEXT),
                    (&reason.as_str(), Type::TEXT),
                    (&request.by, Type::TEXT),
                    (&OutcomeCode::Cancelled.as_str_name(), Type::TEXT),
                ],
            )
            .await?;
        match tag_of(&rows, function)?.as_str() {
            "not_found" => Ok(CancelResult::NotFound),
            "stopping" => Ok(CancelResult::Stopping {
                call_id: call_id_of(&rows, function)?,
                moved: moved(&rows, function)?,
            }),
            "finished" => Ok(CancelResult::Finished {
                call_id: call_id_of(&rows, function)?,
                outcome: finished_outcome(&rows, function)?,
                moved: moved(&rows, function)?,
            }),
            _ => Err(unexpected(function, "a known outcome")),
        }
    }
}

#[cfg(test)]
#[path = "cancellation_test.rs"]
mod cancellation_test;
