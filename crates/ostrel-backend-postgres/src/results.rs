use ostrel_backend::Result;
use ostrel_backend::types::StoredResult;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::BranchResult;
use postgres_types::Type;
use tokio_postgres::Row;

use crate::backend::PostgresBackend;
use crate::functions::{column, field, unexpected};
use crate::outcomes::outcome_named;

const OUTCOME: &str = "r_out";

/// The row of a branch `rows` answered, as the result of the branch.
fn branch_result(row: &Row, call_id: &str, function: &'static str) -> Result<BranchResult> {
    Ok(BranchResult {
        group: column(row, 1)?,
        outcome: outcome_named(row, OUTCOME, call_id, function)?,
        payload: field::<Option<Vec<u8>>>(row, "r_payload")?.unwrap_or_default(),
    })
}

fn branch_results_of(
    rows: &[Row],
    call_id: &str,
    function: &'static str,
) -> Result<Vec<BranchResult>> {
    rows.iter()
        .filter(|row| matches!(column::<String>(row, 0).as_deref(), Ok("branch")))
        .map(|row| branch_result(row, call_id, function))
        .collect()
}

impl PostgresBackend {
    pub(crate) async fn stored_result(&self, id: &CallId) -> Result<Option<StoredResult>> {
        let function = "call_result";
        let call_id = id.to_string();
        let rows = self.read(function, &[(&call_id, Type::TEXT)]).await?;
        let Some(head) = rows
            .first()
            .filter(|row| matches!(column::<String>(row, 0).as_deref(), Ok("call")))
        else {
            return Ok(None);
        };
        let outcome = outcome_named(head, OUTCOME, &call_id, function)?
            .ok_or_else(|| unexpected(function, "the outcome of a completed call"))?;
        Ok(Some(StoredResult {
            outcome: Some(outcome),
            payload: field::<Option<Vec<u8>>>(head, "r_payload")?.unwrap_or_default(),
            branches: branch_results_of(&rows, &call_id, function)?,
        }))
    }

    pub(crate) async fn stored_branch_results(
        &self,
        id: &CallId,
        excluded: &std::collections::BTreeSet<String>,
    ) -> Result<Option<Vec<BranchResult>>> {
        let function = "call_branch_results";
        let call_id = id.to_string();
        let excluded: Vec<&str> = excluded.iter().map(String::as_str).collect();
        let rows = self
            .read(
                function,
                &[(&call_id, Type::TEXT), (&excluded, Type::TEXT_ARRAY)],
            )
            .await?;
        if !rows
            .first()
            .is_some_and(|row| matches!(column::<String>(row, 0).as_deref(), Ok("call")))
        {
            return Ok(None);
        }
        branch_results_of(&rows, &call_id, function).map(Some)
    }
}

#[cfg(test)]
#[path = "results_test.rs"]
mod results_test;
