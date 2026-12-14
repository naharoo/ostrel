use std::collections::{HashSet, VecDeque};
use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_backend::BackendError;
use ostrel_backend::types::{AuditEvent, AuditFilter, Cursor, Page, Paged, Retention};
use ostrel_proto::identifiers::Ts;

use super::sweep::{batch_size, count};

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

const CURSOR_PREFIX: &str = "audit:";

#[derive(Debug)]
struct Stored {
    seq: u64,
    event: AuditEvent,
}

/// The audit events, in the order they were appended, for as long as their retention says.
#[derive(Debug)]
pub(crate) struct AuditState {
    retention: Duration,
    events: VecDeque<Stored>,
    ids: HashSet<String>,
    next_seq: u64,
}

impl Default for AuditState {
    fn default() -> Self {
        Self {
            retention: Retention::default().audit,
            events: VecDeque::new(),
            ids: HashSet::new(),
            next_seq: 0,
        }
    }
}

impl AuditState {
    pub(crate) fn keep_for(&mut self, retention: Duration) {
        self.retention = retention;
    }

    /// Deletes the oldest events whose retention ended, then keeps `event` unless an event of its id is kept.
    pub(crate) fn append(&mut self, event: AuditEvent, now: Ts) -> Result<(), AuditError> {
        if event.id.is_empty() {
            return Err(AuditError::MissingId);
        }
        if event.action.is_empty() {
            return Err(AuditError::MissingAction { id: event.id });
        }
        if event.at_unix_us < 0 {
            return Err(AuditError::BeforeUnixEpoch {
                at_unix_us: event.at_unix_us,
                id: event.id,
            });
        }
        self.expire(now, usize::MAX);
        if self.ids.insert(event.id.clone()) {
            let seq = self.next_seq;
            self.next_seq += 1;
            self.events.push_back(Stored { seq, event });
        }
        Ok(())
    }

    /// The events matching `filter` whose retention has not ended at `now`, newest appended first.
    pub(crate) fn list(
        &self,
        filter: &AuditFilter,
        page: &Page,
        now: Ts,
    ) -> Result<Paged<AuditEvent>, AuditError> {
        let before = page.after.as_ref().map(parse_cursor).transpose()?;
        let limit = batch_size(page.limit);
        let mut matching = self
            .events
            .iter()
            .rev()
            .filter(|stored| before.is_none_or(|seq| stored.seq < seq))
            .filter(|stored| self.is_kept(&stored.event, now) && matches(filter, &stored.event));
        let items: Vec<&Stored> = matching.by_ref().take(limit).collect();
        let has_more = matching.next().is_some();
        let next = if has_more {
            items.last().map(|stored| cursor_of(stored.seq))
        } else {
            None
        };
        Ok(Paged {
            items: items
                .into_iter()
                .map(|stored| stored.event.clone())
                .collect(),
            next,
        })
    }

    /// Deletes up to `batch` of the oldest events whose retention ended at `now`; how many.
    pub(crate) fn sweep(&mut self, now: Ts, batch: NonZeroU32) -> u64 {
        self.expire(now, batch_size(batch))
    }

    fn expire(&mut self, now: Ts, up_to: usize) -> u64 {
        let mut deleted = 0;
        while deleted < up_to
            && self
                .events
                .front()
                .is_some_and(|stored| !self.is_kept(&stored.event, now))
        {
            if let Some(stored) = self.events.pop_front() {
                self.ids.remove(&stored.event.id);
                deleted += 1;
            }
        }
        count(deleted)
    }

    fn is_kept(&self, event: &AuditEvent, now: Ts) -> bool {
        let retention = i64::try_from(self.retention.as_micros()).unwrap_or(i64::MAX);
        event.at_unix_us.saturating_add(retention) > now.unix_micros()
    }
}

fn matches(filter: &AuditFilter, event: &AuditEvent) -> bool {
    filter
        .action
        .as_ref()
        .is_none_or(|action| event.action == *action)
        && filter
            .since
            .is_none_or(|since| event.at_unix_us >= since.unix_micros())
}

fn parse_cursor(cursor: &Cursor) -> Result<u64, AuditError> {
    cursor
        .as_str()
        .strip_prefix(CURSOR_PREFIX)
        .and_then(|seq| seq.parse().ok())
        .ok_or_else(|| AuditError::ForeignCursor {
            cursor: cursor.clone(),
        })
}

#[expect(
    clippy::expect_used,
    reason = "a cursor with a prefix is never empty text"
)]
fn cursor_of(seq: u64) -> Cursor {
    Cursor::try_from(format!("{CURSOR_PREFIX}{seq}")).expect("a prefixed cursor is not empty")
}

#[cfg(test)]
#[path = "audit_test.rs"]
mod audit_test;
