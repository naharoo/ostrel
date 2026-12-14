use std::time::Duration;

use ostrel_backend::types::{AuditEvent, AuditFilter, Cursor, Page, Paged};
use ostrel_backend::{BackendError, Result};
use ostrel_proto::identifiers::Ts;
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
}

impl From<AuditError> for BackendError {
    fn from(error: AuditError) -> Self {
        Self::Invalid {
            detail: error.to_string(),
        }
    }
}

/// The append of one audit event: its id, its time, its action and its encoding, with the retention that
/// deletes the events before it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AuditAppending {
    args: ScriptArgs,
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
                .text(&event.id)
                .text(event.at_unix_us)
                .text(&event.action)
                .text(retention.as_micros())
                .bytes(&event.encode_to_vec()),
        })
    }

    pub(crate) fn args(&self) -> &ScriptArgs {
        &self.args
    }

    pub(crate) fn outcome(reply: Value) -> Result<()> {
        let mut reply = Fields::new(ScriptName::AppendAudit, reply)?;
        let tag = reply.text()?;
        if tag != "ok" {
            return Err(reply.unknown_tag(&tag));
        }
        reply.finish()
    }
}

/// A page of the audit events matching a filter, newest appended first, resuming before the stream id its
/// cursor names.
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
                .text(retention.as_micros()),
            limit,
        })
    }

    /// The cursor, one item more than the page holds (which tells whether a next page exists), the action and
    /// the time to match, each empty or negative where nothing is asked, and the retention.
    pub(crate) fn args(&self) -> &ScriptArgs {
        &self.args
    }

    pub(crate) fn page(&self, reply: Value) -> Result<Paged<AuditEvent>> {
        let mut rows = Fields::new(ScriptName::Audit, reply)?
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
            None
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
