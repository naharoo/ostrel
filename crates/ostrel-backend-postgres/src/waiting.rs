use ostrel_backend::Result;
use ostrel_backend::types::{CallMove, CallState, LedTo, Made, Moved, WaitAnswer, WaitEntry};
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use postgres_types::Type;
use tokio_postgres::Row;

use crate::backend::PostgresBackend;
use crate::call_record::call_state;
use crate::functions::{column, parse_stored, unexpected};
use crate::time::ts_from_micros;

/// The call a transition moved, read from `row` at the columns from `first` on: the op, the exchange pattern, the
/// admission time, whether the call's trace is sampled and its trace id.
pub(crate) fn call_move(
    row: &Row,
    first: usize,
    left: CallState,
    entered: CallState,
    function: &'static str,
) -> Result<CallMove> {
    let pattern: i32 = column(row, first + 1)?;
    let trace_id: String = column(row, first + 4)?;
    Ok(CallMove {
        op: parse_stored(&column::<String>(row, first)?, function)?,
        exchange_pattern: ExchangePattern::try_from(pattern)
            .map_err(|_unknown| unexpected(function, "a known exchange pattern"))?,
        admitted_at: ts_from_micros(column(row, first + 2)?)?,
        left,
        entered,
        outcome: None,
        led_to: LedTo::Nothing,
        sampled: column(row, first + 3)?,
        trace_id: Some(trace_id).filter(|id| !id.is_empty()),
    })
}

/// The `Made` a function answered as text.
pub(crate) fn made(text: &str, function: &'static str) -> Result<Made> {
    match text {
        "new" => Ok(Made::New),
        "replay" => Ok(Made::Replay),
        _ => Err(unexpected(function, "new or replay")),
    }
}

impl PostgresBackend {
    /// Makes the waits of a checked batch in one function call, each entry its own step, and reads one answer per
    /// entry in the order sent.
    pub(crate) async fn wait_for_responders(
        &self,
        entries: &[WaitEntry],
    ) -> Result<Vec<WaitAnswer>> {
        let function = "wait_calls";
        let call_ids: Vec<String> = entries.iter().map(|entry| entry.call.to_string()).collect();
        let untils: Vec<i64> = entries
            .iter()
            .map(|entry| entry.until.unix_micros())
            .collect();
        let dues: Vec<i64> = entries
            .iter()
            .map(|entry| entry.due().unix_micros())
            .collect();
        let rows = self
            .mutate(
                function,
                &[
                    (&call_ids, Type::TEXT_ARRAY),
                    (&untils, Type::INT8_ARRAY),
                    (&dues, Type::INT8_ARRAY),
                ],
            )
            .await?;
        if rows.len() != entries.len() {
            return Err(unexpected(function, "one row per wait entry"));
        }
        rows.iter()
            .enumerate()
            .map(|(index, row)| answer(row, index, function))
            .collect()
    }
}

/// The answer of the entry at `index`: its row names its position, which must be the entry's own.
fn answer(row: &Row, index: usize, function: &'static str) -> Result<WaitAnswer> {
    let position: i32 = column(row, 0)?;
    if usize::try_from(position).ok() != index.checked_add(1) {
        return Err(unexpected(
            function,
            "the answers in the order of the entries",
        ));
    }
    match column::<String>(row, 1)?.as_str() {
        "stale" => Ok(WaitAnswer::Stale {
            state: column::<Option<String>>(row, 3)?
                .map(|state| call_state(&state, function))
                .transpose()?,
        }),
        "beyond_deadline" => Ok(WaitAnswer::BeyondDeadline {
            deadline: ts_from_micros(column(row, 4)?)?,
        }),
        "applied" => {
            let made = made(&column::<String>(row, 2)?, function)?;
            let left = call_state(&column::<String>(row, 3)?, function)?;
            Ok(WaitAnswer::Applied(Moved {
                made,
                call: call_move(row, 5, left, CallState::Waiting, function)?,
                attempts: Vec::new(),
            }))
        }
        _ => Err(unexpected(function, "a known outcome")),
    }
}

#[cfg(test)]
#[path = "waiting_test.rs"]
mod waiting_test;
