use ostrel_backend::Result;
use ostrel_backend::types::{AttemptMove, AttemptPhase, CallMove, LedTo, Moved};
use ostrel_gateway_proto::identifiers::{AttemptNumber, AttemptRef, CallId};
use ostrel_gateway_proto::ostrel::gateway::v1::{ExchangePattern, Outcome};
use tokio_postgres::Row;

use crate::call_record::call_state;
use crate::functions::{column, parse_stored, unexpected, within};
use crate::outcomes::outcome_at;
use crate::time::ts_from_micros;
use crate::waiting::made;

/// The tag of the first row of an answer of the move-returning functions.
pub(crate) fn tag_of(rows: &[Row], function: &'static str) -> Result<String> {
    let head = rows.first().ok_or_else(|| unexpected(function, "a row"))?;
    column(head, 0)
}

/// The detail of the first row: what a step refused as invalid says.
pub(crate) fn detail_of(rows: &[Row], function: &'static str) -> Result<String> {
    let head = rows.first().ok_or_else(|| unexpected(function, "a row"))?;
    Ok(column::<Option<String>>(head, 24)?.unwrap_or_default())
}

/// Whether the step the answer describes ended the call's branch for good.
pub(crate) fn is_final(rows: &[Row], function: &'static str) -> Result<bool> {
    let head = rows.first().ok_or_else(|| unexpected(function, "a row"))?;
    Ok(column::<Option<bool>>(head, 23)?.unwrap_or(false))
}

/// The call id the head row names.
pub(crate) fn call_id_of(rows: &[Row], function: &'static str) -> Result<CallId> {
    let head = rows.first().ok_or_else(|| unexpected(function, "a row"))?;
    parse_stored(&column::<String>(head, 3)?, function)
}

/// The outcome a cancel finished the call with, which the head row carries in the columns of an attempt's.
pub(crate) fn finished_outcome(rows: &[Row], function: &'static str) -> Result<Outcome> {
    let head = rows.first().ok_or_else(|| unexpected(function, "a row"))?;
    let call_id = column::<String>(head, 3)?;
    outcome_at(head, 30, &call_id, function)?
        .ok_or_else(|| unexpected(function, "the outcome of a finished call"))
}

fn phase(name: &str, function: &'static str) -> Result<AttemptPhase> {
    match name {
        "RUNNING" => Ok(AttemptPhase::Running),
        "STOPPING" => Ok(AttemptPhase::Stopping),
        "ENDED" => Ok(AttemptPhase::Ended),
        _ => Err(unexpected(function, "an attempt phase")),
    }
}

fn led_to(head: &Row, function: &'static str) -> Result<LedTo> {
    match column::<Option<String>>(head, 15)?.as_deref() {
        None => Ok(LedTo::Nothing),
        Some("retry") => Ok(LedTo::Retry {
            outcome: outcome_at(head, 16, "", function)?
                .ok_or_else(|| unexpected(function, "the outcome of the attempt retried"))?,
            attempt: attempt_number(column(head, 20)?, function)?,
            at: ts_from_micros(column(head, 21)?)?,
        }),
        Some("redelivery") => Ok(LedTo::Redelivery {
            group: parse_stored(&column::<String>(head, 22)?, function)?,
        }),
        Some(_) => Err(unexpected(function, "a known continuation")),
    }
}

fn attempt_number(value: i32, function: &'static str) -> Result<AttemptNumber> {
    AttemptNumber::try_from(within::<u32>(i64::from(value), function)?)
        .map_err(|_zero| unexpected(function, "an attempt number above zero"))
}

fn attempt_move(row: &Row, call_id: CallId, function: &'static str) -> Result<AttemptMove> {
    Ok(AttemptMove {
        attempt: AttemptRef {
            call_id,
            branch: parse_stored(&column::<String>(row, 25)?, function)?,
            attempt: attempt_number(column(row, 26)?, function)?,
        },
        op: parse_stored(&column::<String>(row, 6)?, function)?,
        group: parse_stored(&column::<String>(row, 27)?, function)?,
        left: phase(&column::<String>(row, 28)?, function)?,
        entered: phase(&column::<String>(row, 29)?, function)?,
        outcome: outcome_at(row, 30, "", function)?,
    })
}

/// The move the rows of an applied step describe: the call, then the attempts that changed phase.
pub(crate) fn moved(rows: &[Row], function: &'static str) -> Result<Moved> {
    let head = rows.first().ok_or_else(|| unexpected(function, "a row"))?;
    let call_id = call_id_of(rows, function)?;
    let pattern: i32 = column(head, 7)?;
    let trace_id: String = column(head, 10)?;
    let attempts = rows
        .iter()
        .skip(1)
        .map(|row| attempt_move(row, call_id, function))
        .collect::<Result<Vec<_>>>()?;
    Ok(Moved {
        made: made(&column::<String>(head, 2)?, function)?,
        call: CallMove {
            op: parse_stored(&column::<String>(head, 6)?, function)?,
            exchange_pattern: ExchangePattern::try_from(pattern)
                .map_err(|_unknown| unexpected(function, "a known exchange pattern"))?,
            admitted_at: ts_from_micros(column(head, 8)?)?,
            left: call_state(&column::<String>(head, 4)?, function)?,
            entered: call_state(&column::<String>(head, 5)?, function)?,
            outcome: outcome_at(head, 11, &call_id.to_string(), function)?,
            led_to: led_to(head, function)?,
            sampled: column(head, 9)?,
            trace_id: Some(trace_id).filter(|id| !id.is_empty()),
        },
        attempts,
    })
}

#[cfg(test)]
#[path = "moved_test.rs"]
mod moved_test;
