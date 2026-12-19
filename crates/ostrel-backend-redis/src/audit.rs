use std::time::Duration;

use ostrel_backend::types::{
    AUDIT_FUTURE_BOUND, AUDIT_SCAN_BUDGET, AuditEvent, AuditFilter, Cursor, Page, Paged,
};
use ostrel_backend::{BackendError, Result};
use ostrel_gateway_proto::identifiers::Ts;
use prost::Message as _;
use redis::Value;

use crate::reply::Fields;
use crate::scripts::{ScriptArgs, ScriptName};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum AuditError {
    #[error("an audit event needs an id")]
    MissingId,
    #[error("audit event {id} needs an action")]
    MissingAction { id: String },
    #[error("audit event {id} is dated {at_unix_us} µs, before the Unix epoch")]
    BeforeUnixEpoch { id: String, at_unix_us: i64 },
    #[error("the audit listing did not hand out cursor {cursor}")]
    ForeignCursor { cursor: Cursor },
    #[error("audit event {id} is dated beyond the bound past the Backend's time")]
    BeyondFutureBound { id: String },
}

impl From<AuditError> for BackendError {
    fn from(error: AuditError) -> Self {
        Self::Invalid {
            detail: error.to_string(),
        }
    }
}

/// The append of one audit event: its time, its action and its encoding, with the retention that deletes the
/// events before it, the bound its time may lie past the Backend's and how many entries one append looks at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AuditAppending {
    args: ScriptArgs,
    id: String,
}

impl AuditAppending {
    pub(crate) fn new(event: &AuditEvent, retention: Duration) -> Result<Self, AuditError> {
        if event.id.is_empty() {
            return Err(AuditError::MissingId);
        }
        if event.action.is_empty() {
            return Err(AuditError::MissingAction {
                id: event.id.clone(),
            });
        }
        if event.at_unix_us < 0 {
            return Err(AuditError::BeforeUnixEpoch {
                id: event.id.clone(),
                at_unix_us: event.at_unix_us,
            });
        }
        Ok(Self {
            args: ScriptArgs::new()
                .text(event.at_unix_us)
                .text(&event.action)
                .text(retention.as_micros())
                .text(AUDIT_FUTURE_BOUND.as_micros())
                .text(AUDIT_SCAN_BUDGET)
                .bytes(&event.encode_to_vec()),
            id: event.id.clone(),
        })
    }

    pub(crate) fn args(&self) -> &ScriptArgs {
        &self.args
    }

    pub(crate) fn outcome(&self, reply: Value) -> Result<()> {
        let mut reply = Fields::new(ScriptName::AppendAudit, reply)?;
        let tag = reply.text()?;
        match tag.as_str() {
            "ok" => reply.finish(),
            "beyond_bound" => Err(AuditError::BeyondFutureBound {
                id: self.id.clone(),
            }
            .into()),
            _ => Err(reply.unknown_tag(&tag)),
        }
    }
}

/// A page of the audit events matching a filter, newest appended first, resuming before the stream id its
/// cursor names. A call that examines as many entries as its budget returns what it found with a cursor to go on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AuditListing {
    args: ScriptArgs,
    limit: usize,
}

impl AuditListing {
    pub(crate) fn new(
        filter: &AuditFilter,
        page: &Page,
        retention: Duration,
    ) -> Result<Self, AuditError> {
        if let Some(cursor) = &page.after
            && !is_stream_id(cursor.as_str())
        {
            return Err(AuditError::ForeignCursor {
                cursor: cursor.clone(),
            });
        }
        let limit = usize::try_from(page.limit.get()).unwrap_or(usize::MAX);
        Ok(Self {
            args: ScriptArgs::new()
                .text(page.after.as_ref().map_or("", Cursor::as_str))
                .text(u64::from(page.limit.get()) + 1)
                .text(filter.action.as_deref().unwrap_or(""))
                .text(filter.since.map_or(-1, Ts::unix_micros))
                .text(retention.as_micros())
                .text(AUDIT_SCAN_BUDGET)
                .text(AUDIT_FUTURE_BOUND.as_micros()),
            limit,
        })
    }

    /// The cursor, one item more than the page holds (which tells whether a next page exists), the action and
    /// the time to match, each empty or negative where nothing is asked, the retention, how many entries a call
    /// examines and the bound an event's time may lie past the Backend's.
    pub(crate) fn args(&self) -> &ScriptArgs {
        &self.args
    }

    pub(crate) fn page(&self, reply: Value) -> Result<Paged<AuditEvent>> {
        let mut reply = Fields::new(ScriptName::Audit, reply)?;
        let examined_up_to = reply.text()?;
        let mut rows = reply
            .rows()?
            .into_iter()
            .map(|mut row| {
                let stream_id = row.text()?;
                let encoded = row.bytes()?;
                let event = AuditEvent::decode(encoded.as_ref()).map_err(|_not_an_event| {
                    row.unexpected(
                        "an encoded audit event",
                        &Value::BulkString(encoded.to_vec()),
                    )
                })?;
                row.finish()?;
                Ok((stream_id, event))
            })
            .collect::<Result<Vec<_>>>()?;
        let next = if rows.len() > self.limit {
            rows.truncate(self.limit);
            rows.last()
                .and_then(|(stream_id, _)| Cursor::try_from(stream_id.as_str()).ok())
        } else {
            Cursor::try_from(examined_up_to).ok()
        };
        Ok(Paged {
            items: rows.into_iter().map(|(_, event)| event).collect(),
            next,
        })
    }
}

/// Whether `text` is a stream id, `milliseconds-sequence`, which is all a cursor this adapter hands out is.
fn is_stream_id(text: &str) -> bool {
    text.split_once('-')
        .is_some_and(|(milliseconds, sequence)| {
            milliseconds.parse::<u64>().is_ok() && sequence.parse::<u64>().is_ok()
        })
}

#[cfg(test)]
#[path = "audit_test.rs"]
mod audit_test;
