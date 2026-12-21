//! What a script reports it made: whether it made its change or found it made, the states the call and its
//! attempts left and entered, and the outcomes they ended with. Scripts reply with it in the same step as the
//! transition, so it never costs a second read.

use ostrel_backend::Result;
use ostrel_backend::types::{AttemptMove, AttemptPhase, CallMove, LedTo, Made, Moved};
use ostrel_gateway_proto::identifiers::{AttemptRef, CallId};
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use redis::Value;

use crate::call_record::state;
use crate::outcomes::{call_outcome, read_outcome};
use crate::reply::Fields;

/// Reads the next field of `reply` as `made, op, exchange pattern (or the call's stored record), admitted at, left, entered, [call outcome],
/// [[branch, attempt, op, group, left, entered, [outcome]]…], led_to, sampled, trace id (empty for none)`, an empty array being an outcome the call or attempt
/// does not have yet.
pub(crate) fn moved(reply: &mut Fields, call_id: CallId) -> Result<Moved> {
    let mut row = reply.nested()?;
    let made = made(&mut row)?;
    let op = row.parse()?;
    let exchange_pattern = exchange_pattern(&mut row)?;
    let admitted_at = row.ts()?;
    let left = state(&mut row)?;
    let entered = state(&mut row)?;
    let outcome = call_outcome(row.nested()?, &call_id.to_string())?;
    let attempts = row
        .nested()?
        .rows()?
        .into_iter()
        .map(|attempt| attempt_move(attempt, call_id))
        .collect::<Result<Vec<_>>>()?;
    let led_to = led_to(row.nested()?)?;
    let sampled = sampled(&mut row)?;
    let trace_id = Some(row.text()?).filter(|id| !id.is_empty());
    row.finish()?;
    Ok(Moved {
        made,
        call: CallMove {
            sampled,
            trace_id,
            led_to,
            op,
            exchange_pattern,
            admitted_at,
            left,
            entered,
            outcome,
        },
        attempts,
    })
}

/// Reads `1` or `0`: whether the call's trace is sampled.
fn sampled(row: &mut Fields) -> Result<bool> {
    match row.int()? {
        0 => Ok(false),
        1 => Ok(true),
        other => Err(row.unexpected(
            "0 or 1 for whether the trace is sampled",
            &Value::Int(other),
        )),
    }
}

/// Reads `nothing`, `retry, [outcome]` or `redelivery, group`: what the end of an attempt led to.
fn led_to(mut row: Fields) -> Result<LedTo> {
    let tag = row.text()?;
    let led_to = match tag.as_str() {
        "nothing" => LedTo::Nothing,
        "retry" => {
            let outcome = read_outcome(row.nested()?)?;
            LedTo::Retry {
                outcome: outcome.ok_or_else(|| {
                    row.unexpected("the outcome of the attempt retried", &Value::Nil)
                })?,
                attempt: row.attempt_number()?,
                at: row.ts()?,
            }
        }
        "redelivery" => LedTo::Redelivery {
            group: row.parse()?,
        },
        _ => return Err(row.unknown_tag(&tag)),
    };
    row.finish()?;
    Ok(led_to)
}

/// A call admitted by a build that did not write the number of its exchange pattern comes as its stored record.
fn exchange_pattern(row: &mut Fields) -> Result<ExchangePattern> {
    let code = if row.next_is_bytes() {
        i64::from(row.call_record_init()?.exchange_pattern)
    } else {
        row.int()?
    };
    i32::try_from(code)
        .ok()
        .and_then(|code| ExchangePattern::try_from(code).ok())
        .filter(|pattern| *pattern != ExchangePattern::Unspecified)
        .ok_or_else(|| row.unexpected("an exchange pattern", &Value::Int(code)))
}

fn made(row: &mut Fields) -> Result<Made> {
    let tag = row.text()?;
    match tag.as_str() {
        "new" => Ok(Made::New),
        "replay" => Ok(Made::Replay),
        _ => Err(row.unknown_tag(&tag)),
    }
}

fn attempt_move(mut row: Fields, call_id: CallId) -> Result<AttemptMove> {
    let branch = row.parse()?;
    let attempt = row.attempt_number()?;
    let op = row.parse()?;
    let group = row.parse()?;
    let left = phase(&mut row)?;
    let entered = phase(&mut row)?;
    let outcome = read_outcome(row.nested()?)?;
    row.finish()?;
    Ok(AttemptMove {
        attempt: AttemptRef {
            call_id,
            branch,
            attempt,
        },
        op,
        group,
        left,
        entered,
        outcome,
    })
}

fn phase(row: &mut Fields) -> Result<AttemptPhase> {
    let name = row.text()?;
    match name.as_str() {
        "RUNNING" => Ok(AttemptPhase::Running),
        "STOPPING" => Ok(AttemptPhase::Stopping),
        "ENDED" => Ok(AttemptPhase::Ended),
        _ => Err(row.unexpected_word("an attempt phase", &name)),
    }
}

#[cfg(test)]
#[path = "moved_test.rs"]
mod moved_test;
