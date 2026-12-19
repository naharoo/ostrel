use ostrel_backend::types::{AttemptProgress, AttemptState};
use ostrel_backend::{BackendError, Result};
use ostrel_gateway_proto::ostrel::gateway::v1::Progress;
use redis::Value;

use crate::reply::Fields;
use crate::scripts::{ScriptArgs, ScriptName};
use crate::ttl::{Ttl, TtlError};

/// A heartbeat: entries renewing attempts' leases, each lease ttl one the Backend can represent.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Renewing<'e> {
    entries: &'e [AttemptProgress],
    lease_ttls: Vec<Ttl>,
}

impl<'e> Renewing<'e> {
    /// An unusable lease ttl in any entry refuses the whole heartbeat.
    pub(crate) fn new(entries: &'e [AttemptProgress]) -> Result<Self, TtlError> {
        let lease_ttls = entries
            .iter()
            .map(|entry| crate::ttl::ttl(entry.lease_ttl))
            .collect::<Result<_, _>>()?;
        Ok(Self {
            entries,
            lease_ttls,
        })
    }

    /// The number of entries, then per entry its attempt, the Session and node it moves to, its lease ttl in
    /// microseconds, whether it carries a progress report, the encoded report without a time, and the report's
    /// id (`0` for no report). A report of default fields encodes to nothing, so its presence is sent apart; the
    /// time of the report is the script's own.
    pub(crate) fn args(&self) -> ScriptArgs {
        let counted = ScriptArgs::new().text(self.entries.len());
        self.entries
            .iter()
            .zip(&self.lease_ttls)
            .fold(counted, |args, (entry, lease_ttl)| {
                let attempt = &entry.attempt_ref;
                let report = entry.progress.as_ref().map(|reported| {
                    prost::Message::encode_to_vec(&Progress {
                        at: None,
                        ..reported.progress.clone()
                    })
                });
                let report_id = entry
                    .progress
                    .as_ref()
                    .map_or(0, |reported| reported.id.get());
                args.text(attempt.call_id)
                    .text(&attempt.branch)
                    .text(attempt.attempt)
                    .text(&entry.session_id)
                    .text(entry.node_id)
                    .text(lease_ttl.micros())
                    .text(if report.is_some() { "1" } else { "0" })
                    .bytes(&report.unwrap_or_default())
                    .text(report_id)
            })
    }

    /// Reads one state per entry, in order, or the refusal of a lease the script found ends beyond the time range,
    /// naming its entry by number from 1.
    pub(crate) fn states(&self, reply: Value) -> Result<Vec<AttemptState>> {
        let mut reply = Fields::new(ScriptName::Progress, reply)?;
        let tag = reply.text()?;
        match tag.as_str() {
            "renewed" => {
                let rows = reply.nested()?.rows()?;
                if rows.len() != self.entries.len() {
                    let count = i64::try_from(rows.len()).unwrap_or(i64::MAX);
                    return Err(
                        reply.unexpected("one state per heartbeat entry", &Value::Int(count))
                    );
                }
                let states = rows.into_iter().map(state).collect();
                reply.finish()?;
                states
            }
            "beyond_time_range" => {
                let number = reply.int()?;
                let lease_ttl = usize::try_from(number)
                    .ok()
                    .and_then(|number| number.checked_sub(1))
                    .and_then(|index| self.lease_ttls.get(index))
                    .ok_or_else(|| {
                        reply.unexpected("the number of a heartbeat entry", &Value::Int(number))
                    })?;
                Err(crate::ttl::beyond_range(*lease_ttl, &mut reply))
            }
            _ => Err(reply.unknown_tag(&tag)),
        }
    }
}

/// Reads `running`, `cancel_requested` with the stop reason, or `gone`.
fn state(mut row: Fields) -> Result<AttemptState, BackendError> {
    let tag = row.text()?;
    let state = match tag.as_str() {
        "running" => AttemptState::Running,
        "cancel_requested" => AttemptState::CancelRequested {
            reason: row.text()?,
        },
        "gone" => AttemptState::Gone,
        _ => return Err(row.unknown_tag(&tag)),
    };
    row.finish()?;
    Ok(state)
}

#[cfg(test)]
#[path = "attempt_progress_test.rs"]
mod attempt_progress_test;
