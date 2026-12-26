use ostrel_backend::types::{
    CallMove, CallState, LedTo, Made, Moved, Transition, check_time_range,
};
use ostrel_backend::{BackendError, Result};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_values::Ts;
use postgres_types::Type;
use tokio_postgres::Row;

use crate::backend::PostgresBackend;
use crate::call_record::call_state;
use crate::functions::{column, only_row, parse_stored, unexpected};
use crate::time::ts_from_micros;

/// Why a wait is refused, whatever the state of its call.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum WaitError {
    #[error("the re-check {recheck_at} of call {call_id} is after the end of its wait {until}")]
    RecheckAfterEnd {
        call_id: CallId,
        until: Ts,
        recheck_at: Ts,
    },
    #[error("the end {until} of the wait of call {call_id} is beyond the backend time range")]
    UntilBeyondRange { call_id: CallId, until: Ts },
    #[error("the wait of call {call_id} ends at {until}, after its deadline {deadline}")]
    BeyondDeadline {
        call_id: CallId,
        until: Ts,
        deadline: Ts,
    },
}

impl From<WaitError> for BackendError {
    fn from(error: WaitError) -> Self {
        Self::Invalid {
            detail: error.to_string(),
        }
    }
}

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
    pub(crate) async fn wait_for_responders(
        &self,
        call_id: &CallId,
        until: Ts,
        recheck_at: Option<Ts>,
    ) -> Result<Transition> {
        let function = "wait_call";
        if check_time_range(until).is_err() {
            return Err(WaitError::UntilBeyondRange {
                call_id: *call_id,
                until,
            }
            .into());
        }
        let due = recheck_at.unwrap_or(until);
        if due > until {
            return Err(WaitError::RecheckAfterEnd {
                call_id: *call_id,
                until,
                recheck_at: due,
            }
            .into());
        }
        let rows = self
            .mutate(
                function,
                &[
                    (&call_id.to_string(), Type::TEXT),
                    (&until.unix_micros(), Type::INT8),
                    (&due.unix_micros(), Type::INT8),
                ],
            )
            .await?;
        let row = only_row(&rows, function)?;
        match column::<String>(row, 0)?.as_str() {
            "stale" => Ok(Transition::Stale),
            "beyond_deadline" => Err(WaitError::BeyondDeadline {
                call_id: *call_id,
                until,
                deadline: ts_from_micros(column(row, 3)?)?,
            }
            .into()),
            "applied" => {
                let made = made(&column::<String>(row, 1)?, function)?;
                let left = call_state(&column::<String>(row, 2)?, function)?;
                Ok(Transition::Applied(Moved {
                    made,
                    call: call_move(row, 4, left, CallState::Waiting, function)?,
                    attempts: Vec::new(),
                }))
            }
            _ => Err(unexpected(function, "a known outcome")),
        }
    }
}

#[cfg(test)]
#[path = "waiting_test.rs"]
mod waiting_test;
