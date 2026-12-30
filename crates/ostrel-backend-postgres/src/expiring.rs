use std::time::Duration;

use ostrel_backend::types::{
    ClaimId, Expired, ExpiryId, ExpiryKind, ExpirySubject, ExpirySubjectKind,
};
use ostrel_backend::{BackendError, CLAIM_REPLAY_WINDOW, Result};
use ostrel_gateway_proto::identifiers::{AttemptNumber, AttemptRef, Branch, CallId};
use postgres_types::Type;

use crate::backend::PostgresBackend;
use crate::error::PostgresBackendError;
use crate::functions::{column, only_row, unexpected, within};
use crate::ttl::{beyond_range, ttl_micros};

/// Separates the parts of a branch or attempt subject in an expiry id. Neither call ids nor group names contain
/// it.
const SUBJECT_SEPARATOR: char = '|';

/// The entry of `kind` with id `id`, its subject read back from the id: a node id, a call id, `call_id|branch` or
/// `call_id|branch|attempt`, with an empty branch for a unicast call. The id is the subject the entry is stored under.
pub(crate) fn expired(kind: ExpiryKind, id: &str) -> Result<Expired, PostgresBackendError> {
    let unreadable = || PostgresBackendError::ExpiryIdUnreadable {
        kind,
        id: id.to_owned(),
    };
    let expiry_id = ExpiryId::try_from(id).map_err(|_empty| unreadable())?;
    let subject = subject(kind.subject_kind(), id).ok_or_else(unreadable)?;
    Expired::new(expiry_id, kind, subject).map_err(|_mismatch| unreadable())
}

fn subject(kind: ExpirySubjectKind, id: &str) -> Option<ExpirySubject> {
    let mut parts = id.split(SUBJECT_SEPARATOR);
    let subject = match kind {
        ExpirySubjectKind::Node => ExpirySubject::Node(parts.next()?.parse().ok()?),
        ExpirySubjectKind::Call => ExpirySubject::Call(parts.next()?.parse().ok()?),
        ExpirySubjectKind::Branch => ExpirySubject::Branch {
            call_id: parts.next()?.parse().ok()?,
            branch: parts.next()?.parse().ok()?,
        },
        ExpirySubjectKind::Attempt => {
            let call_id: CallId = parts.next()?.parse().ok()?;
            let branch: Branch = parts.next()?.parse().ok()?;
            let attempt = AttemptNumber::try_from(parts.next()?.parse::<u32>().ok()?).ok()?;
            ExpirySubject::Attempt(AttemptRef {
                call_id,
                branch,
                attempt,
            })
        }
    };
    parts.next().is_none().then_some(subject)
}

/// A batch the Backend accepts, as the number a function takes; `what` names the request in the refusal.
pub(crate) fn positive_batch(batch: u32, what: &'static str) -> Result<i64> {
    if batch == 0 {
        return Err(BackendError::Invalid {
            detail: format!("{what} needs a batch of at least one"),
        });
    }
    Ok(i64::from(batch))
}

impl PostgresBackend {
    pub(crate) async fn claim_due_entries(
        &self,
        claim_id: &ClaimId,
        kind: ExpiryKind,
        batch: u32,
        claim_ttl: Duration,
    ) -> Result<Vec<Expired>> {
        let function = "claim_expired";
        let batch = positive_batch(batch, "a claim of expired entries")?;
        let ttl = ttl_micros(claim_ttl, function)?;
        let rows = self
            .mutate(
                function,
                &[
                    (&claim_id.as_str(), Type::TEXT),
                    (&kind.name(), Type::TEXT),
                    (&batch, Type::INT8),
                    (&ttl, Type::INT8),
                ],
            )
            .await?;
        let Some((head, entries)) = rows.split_first() else {
            return Err(unexpected(function, "a head row"));
        };
        match column::<String>(head, 0)?.as_str() {
            "claimed" => entries
                .iter()
                .map(|row| Ok(expired(kind, &column::<String>(row, 1)?)?))
                .collect(),
            "claim_reused" => Err(BackendError::Invalid {
                detail: "a claim id was sent again with another batch or claim ttl".to_owned(),
            }),
            "beyond_time_range" => Err(beyond_range(column(head, 2)?, claim_ttl)?),
            _ => Err(unexpected(function, "a known outcome")),
        }
    }

    pub(crate) async fn release_claim(&self, kind: ExpiryKind, claim_id: &ClaimId) -> Result<()> {
        self.mutate(
            "release_expired",
            &[(&kind.name(), Type::TEXT), (&claim_id.as_str(), Type::TEXT)],
        )
        .await
        .map(drop)
    }

    pub(crate) async fn acknowledge_entries(
        &self,
        kind: ExpiryKind,
        claim_id: &ClaimId,
        ids: &[ExpiryId],
    ) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let ids: Vec<&str> = ids.iter().map(ExpiryId::as_str).collect();
        self.mutate(
            "ack_expired",
            &[
                (&kind.name(), Type::TEXT),
                (&claim_id.as_str(), Type::TEXT),
                (&ids, Type::TEXT_ARRAY),
            ],
        )
        .await
        .map(drop)
    }

    pub(crate) async fn sweep_calls(&self, batch: u32) -> Result<u64> {
        let function = "sweep_calls";
        let replay_window =
            i64::try_from((CLAIM_REPLAY_WINDOW + self.pool.silence_bound()).as_micros())
                .map_err(|_beyond| unexpected(function, "a replay window in range"))?;
        let rows = self
            .mutate(
                function,
                &[
                    (&i64::from(batch), Type::INT8),
                    (&replay_window, Type::INT8),
                ],
            )
            .await?;
        within(column(only_row(&rows, function)?, 0)?, function)
    }

    pub(crate) async fn sweep_results(&self, batch: u32) -> Result<u64> {
        self.sweep_batch("sweep_results", batch).await
    }

    pub(crate) async fn sweep_dedup(&self, batch: u32) -> Result<u64> {
        let function = "sweep_dedup";
        let margin = i64::try_from(self.pool.silence_bound().as_micros())
            .map_err(|_beyond| unexpected(function, "a margin in range"))?;
        let rows = self
            .mutate(
                function,
                &[(&i64::from(batch), Type::INT8), (&margin, Type::INT8)],
            )
            .await?;
        within(column(only_row(&rows, function)?, 0)?, function)
    }

    pub(crate) async fn sweep_quotas(&self, batch: u32) -> Result<u64> {
        self.sweep_batch("sweep_quotas", batch).await
    }

    async fn sweep_batch(&self, function: &'static str, batch: u32) -> Result<u64> {
        let rows = self
            .mutate(function, &[(&i64::from(batch), Type::INT8)])
            .await?;
        within(column(only_row(&rows, function)?, 0)?, function)
    }
}

#[cfg(test)]
#[path = "expiring_test.rs"]
mod expiring_test;
