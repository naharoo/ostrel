use ostrel_backend::types::{
    CallFilter, CallSummary, Cursor, DedupRecord, DedupRecordState, Page, Paged, StateFilter,
    dedup_hash,
};
use ostrel_backend::{BackendError, Result};
use ostrel_gateway_proto::identifiers::{CallId, OpId};
use postgres_types::Type;

use crate::admission::name_of_hashes;
use crate::backend::PostgresBackend;
use crate::call_record::{CALL_STATES, call_state, parse_hash, state_name};
use crate::functions::{column, parse_stored, unexpected};
use crate::outcomes::outcome_at;
use crate::ttl::instant;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
enum ListCallsError {
    #[error("the calls listing did not hand out cursor {cursor}")]
    ForeignCursor { cursor: Cursor },
}

impl From<ListCallsError> for BackendError {
    fn from(error: ListCallsError) -> Self {
        Self::Invalid {
            detail: error.to_string(),
        }
    }
}

/// The call id a cursor of this listing stands for: the listing hands out the id of the last call of a page.
fn call_after(cursor: Cursor) -> std::result::Result<String, ListCallsError> {
    cursor
        .as_str()
        .parse::<CallId>()
        .map(|call_id| call_id.to_string())
        .map_err(|_not_a_call_id| ListCallsError::ForeignCursor { cursor })
}

fn names_matching(state: StateFilter) -> Vec<&'static str> {
    CALL_STATES
        .into_iter()
        .filter(|candidate| state.matches(*candidate))
        .map(state_name)
        .collect()
}

impl PostgresBackend {
    pub(crate) async fn list_calls(
        &self,
        filter: CallFilter,
        page: Page,
    ) -> Result<Paged<CallSummary>> {
        let function = "list_calls";
        let after = page.after.map(call_after).transpose()?;
        let limit = usize::try_from(page.limit.get()).unwrap_or(usize::MAX);
        let wanted = i32::try_from(page.limit.get().saturating_add(1)).unwrap_or(i32::MAX);
        let op = filter.op.as_ref().map(ToString::to_string);
        let since = filter.since.map(ostrel_values::Ts::unix_micros);
        let states = filter.state.map(names_matching);
        let rows = self
            .read(
                function,
                &[
                    (&after, Type::TEXT),
                    (&wanted, Type::INT4),
                    (&op, Type::TEXT),
                    (&filter.client_id, Type::TEXT),
                    (&filter.tenant, Type::TEXT),
                    (&since, Type::INT8),
                    (&states, Type::TEXT_ARRAY),
                ],
            )
            .await?;
        let mut items = rows
            .iter()
            .map(|row| {
                let call_id: CallId = parse_stored(&column::<String>(row, 0)?, function)?;
                Ok(CallSummary {
                    call_id,
                    op: parse_stored(&column::<String>(row, 1)?, function)?,
                    state: call_state(&column::<String>(row, 2)?, function)?,
                    tenant: column(row, 3)?,
                    scope: column(row, 4)?,
                    client_id: column(row, 5)?,
                    admitted_at: instant(column(row, 6)?)?,
                    deadline: instant(column(row, 7)?)?,
                    outcome: outcome_at(row, 8, &call_id.to_string(), function)?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let next = if items.len() > limit {
            items.truncate(limit);
            items
                .last()
                .and_then(|last| Cursor::try_from(last.call_id.to_string()).ok())
        } else {
            None
        };
        Ok(Paged { items, next })
    }

    pub(crate) async fn stored_dedup_record(
        &self,
        op: &OpId,
        scope: &str,
        key: &str,
    ) -> Result<Option<DedupRecord>> {
        let function = "dedup_record_of";
        let name = record_name_of(op, scope, key);
        let rows = self.read(function, &[(&name, Type::TEXT)]).await?;
        let Some(row) = rows.first() else {
            return Ok(None);
        };
        let cached: bool = column(row, 3)?;
        let state = match column::<String>(row, 2)?.as_str() {
            "IN_FLIGHT" => DedupRecordState::InFlight,
            "COMPLETED" => DedupRecordState::Completed { cached },
            _ => return Err(unexpected(function, "a dedup record state")),
        };
        Ok(Some(DedupRecord {
            call_id: parse_stored(&column::<String>(row, 0)?, function)?,
            request_hash: parse_hash(&column::<String>(row, 1)?)?,
            state,
            admitted_at: instant(column(row, 4)?)?,
            expires_at: column::<Option<i64>>(row, 5)?.map(instant).transpose()?,
        }))
    }
}

pub(crate) fn record_name_of(op: &OpId, scope: &str, key: &str) -> String {
    name_of_hashes(op, &dedup_hash(scope), &dedup_hash(key))
}

#[cfg(test)]
#[path = "listing_test.rs"]
mod listing_test;
