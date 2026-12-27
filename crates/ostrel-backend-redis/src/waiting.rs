use ostrel_backend::types::{CallState, WaitAnswer, WaitEntry};
use ostrel_backend::{BackendError, Result};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_values::Ts;
use redis::Value;

use crate::call_record;
use crate::moved::moved;
use crate::reply::Fields;
use crate::scripts::{ScriptArgs, ScriptName};
use crate::ttl::is_within_time_range;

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
}

impl From<WaitError> for BackendError {
    fn from(error: WaitError) -> Self {
        Self::Invalid {
            detail: error.to_string(),
        }
    }
}

/// A call waiting for a responder until the end of its wait, with its `Wait` entry due at a re-check or at that
/// end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Waiting {
    call_id: CallId,
    until: Ts,
    due: Ts,
}

impl Waiting {
    /// Checked before the call is looked up: a wait the Backend cannot keep is refused whatever its call's state.
    pub(crate) fn new(
        call_id: CallId,
        until: Ts,
        recheck_at: Option<Ts>,
    ) -> Result<Self, WaitError> {
        if !is_within_time_range(until) {
            return Err(WaitError::UntilBeyondRange { call_id, until });
        }
        let due = recheck_at.unwrap_or(until);
        if due > until {
            return Err(WaitError::RecheckAfterEnd {
                call_id,
                until,
                recheck_at: due,
            });
        }
        Ok(Self {
            call_id,
            until,
            due,
        })
    }

    /// Reads the answer of one entry: `applied` with what the wait made, `stale` with the state the call is in
    /// (empty where it is unknown), or `beyond_deadline` with the call's deadline.
    fn answer(&self, mut row: Fields) -> Result<WaitAnswer> {
        let tag = row.text()?;
        let answer = match tag.as_str() {
            "applied" => WaitAnswer::Applied(moved(&mut row, self.call_id)?),
            "stale" => WaitAnswer::Stale {
                state: stale_state(&mut row)?,
            },
            "beyond_deadline" => WaitAnswer::BeyondDeadline {
                deadline: row.ts()?,
            },
            _ => return Err(row.unknown_tag(&tag)),
        };
        row.finish()?;
        Ok(answer)
    }
}

fn stale_state(row: &mut Fields) -> Result<Option<CallState>> {
    let name = row.text()?;
    if name.is_empty() {
        return Ok(None);
    }
    let mut named = Fields::new(
        ScriptName::Wait,
        Value::Array(vec![Value::BulkString(name.into_bytes())]),
    )?;
    let state = call_record::state(&mut named)?;
    named.finish()?;
    Ok(Some(state))
}

/// The waits of a batch, each checked as a [`Waiting`] is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WaitingBatch {
    waits: Vec<Waiting>,
}

impl WaitingBatch {
    pub(crate) fn new(entries: &[WaitEntry]) -> Result<Self, WaitError> {
        let waits = entries
            .iter()
            .map(|entry| Waiting::new(entry.call, entry.until, entry.recheck_at))
            .collect::<Result<_, _>>()?;
        Ok(Self { waits })
    }

    pub(crate) fn args(&self) -> ScriptArgs {
        self.waits
            .iter()
            .fold(ScriptArgs::new().text(self.waits.len()), |args, wait| {
                args.text(wait.call_id).text(wait.until).text(wait.due)
            })
    }

    /// Reads one answer per entry, in order.
    pub(crate) fn answers(&self, reply: Value) -> Result<Vec<WaitAnswer>> {
        let mut reply = Fields::new(ScriptName::Wait, reply)?;
        let tag = reply.text()?;
        if tag != "waited" {
            return Err(reply.unknown_tag(&tag));
        }
        let rows = reply.nested()?.rows()?;
        if rows.len() != self.waits.len() {
            let count = i64::try_from(rows.len()).unwrap_or(i64::MAX);
            return Err(reply.unexpected("one answer per wait entry", &Value::Int(count)));
        }
        let answers = rows
            .into_iter()
            .zip(&self.waits)
            .map(|(row, wait)| wait.answer(row))
            .collect();
        reply.finish()?;
        answers
    }
}

#[cfg(test)]
#[path = "waiting_test.rs"]
mod waiting_test;
