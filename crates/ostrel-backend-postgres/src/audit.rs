use std::time::Duration;

use ostrel_backend::types::{
    AUDIT_FUTURE_BOUND, AUDIT_SCAN_BUDGET, AuditEvent, AuditFilter, Cursor, Page, Paged,
};
use ostrel_backend::{BackendError, Result};
use postgres_types::Type;
use prost::Message as _;

use crate::backend::PostgresBackend;
use crate::functions::{column, only_row, unexpected, within};

/// What a cursor this listing hands out starts with, followed by the position of the entry it goes on from.
const CURSOR_PREFIX: &str = "audit:";

/// Why an audit method is refused, before it reaches the database or by the function that judged the time.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum AuditError {
    #[error("an audit event needs an id")]
    MissingId,
    #[error("audit event {id} needs an action")]
    MissingAction { id: String },
    #[error("audit event {id} is dated {at_unix_us} µs, before the Unix epoch")]
    BeforeUnixEpoch { id: String, at_unix_us: i64 },
    #[error("audit event {id} is dated {at_unix_us} µs, beyond the bound past the Backend's time")]
    BeyondFutureBound { id: String, at_unix_us: i64 },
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

/// A length of time as the microseconds a function takes, the largest number the database holds where it is
/// longer.
fn micros(length: Duration) -> i64 {
    i64::try_from(length.as_micros()).unwrap_or(i64::MAX)
}

pub(crate) fn check_event(event: &AuditEvent) -> Result<(), AuditError> {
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
    Ok(())
}

pub(crate) fn seq_after(cursor: &Cursor) -> Result<i64, AuditError> {
    cursor
        .as_str()
        .strip_prefix(CURSOR_PREFIX)
        .and_then(|seq| seq.parse::<u64>().ok())
        .and_then(|seq| i64::try_from(seq).ok())
        .ok_or_else(|| AuditError::ForeignCursor {
            cursor: cursor.clone(),
        })
}

#[expect(
    clippy::expect_used,
    reason = "a cursor with a prefix is never empty text"
)]
pub(crate) fn cursor_at(seq: i64) -> Cursor {
    Cursor::try_from(format!("{CURSOR_PREFIX}{seq}")).expect("a prefixed cursor is not empty")
}

impl PostgresBackend {
    pub(crate) async fn keep_audit_event(&self, event: AuditEvent) -> Result<()> {
        let function = "append_audit";
        check_event(&event)?;
        let scan = i64::try_from(AUDIT_SCAN_BUDGET)
            .map_err(|_beyond| unexpected(function, "a scan budget in range"))?;
        let rows = self
            .mutate(
                function,
                &[
                    (&event.at_unix_us, Type::INT8),
                    (&event.action, Type::TEXT),
                    (&event.encode_to_vec(), Type::BYTEA),
                    (&micros(self.retention.audit), Type::INT8),
                    (&micros(AUDIT_FUTURE_BOUND), Type::INT8),
                    (&scan, Type::INT8),
                ],
            )
            .await?;
        match column::<String>(only_row(&rows, function)?, 0)?.as_str() {
            "ok" => Ok(()),
            "beyond_bound" => Err(AuditError::BeyondFutureBound {
                id: event.id,
                at_unix_us: event.at_unix_us,
            }
            .into()),
            _ => Err(unexpected(function, "a known outcome")),
        }
    }

    pub(crate) async fn audit_events(
        &self,
        filter: AuditFilter,
        page: Page,
    ) -> Result<Paged<AuditEvent>> {
        let function = "audit_page";
        let before = page.after.as_ref().map(seq_after).transpose()?;
        let limit = i64::from(page.limit.get());
        let budget = i64::try_from(AUDIT_SCAN_BUDGET)
            .map_err(|_beyond| unexpected(function, "a scan budget in range"))?;
        let rows = self
            .read(
                function,
                &[
                    (&before, Type::INT8),
                    (&filter.action, Type::TEXT),
                    (
                        &filter.since.map(ostrel_values::Ts::unix_micros),
                        Type::INT8,
                    ),
                    (&micros(self.retention.audit), Type::INT8),
                    (&limit, Type::INT8),
                    (&budget, Type::INT8),
                    (&micros(AUDIT_FUTURE_BOUND), Type::INT8),
                ],
            )
            .await?;
        let mut items = Vec::new();
        let mut next = None;
        for row in &rows {
            match column::<String>(row, 0)?.as_str() {
                "event" => items.push(
                    AuditEvent::decode(column::<Vec<u8>>(row, 2)?.as_slice())
                        .map_err(|_undecodable| unexpected(function, "an encoded audit event"))?,
                ),
                "next" => next = Some(cursor_at(column(row, 1)?)),
                _ => return Err(unexpected(function, "a known kind of row")),
            }
        }
        Ok(Paged { items, next })
    }

    pub(crate) async fn sweep_audit(&self, batch: u32) -> Result<u64> {
        let function = "sweep_audit";
        let rows = self
            .mutate(
                function,
                &[
                    (&i64::from(batch), Type::INT8),
                    (&micros(self.retention.audit), Type::INT8),
                ],
            )
            .await?;
        within(column(only_row(&rows, function)?, 0)?, function)
    }
}

#[cfg(test)]
#[path = "audit_test.rs"]
mod audit_test;
