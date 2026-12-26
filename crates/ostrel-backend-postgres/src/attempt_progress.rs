use ostrel_backend::Result;
use ostrel_backend::types::{AttemptProgress, AttemptState};
use postgres_types::Type;

use crate::backend::PostgresBackend;
use crate::functions::{column, unexpected};
use crate::ttl::{beyond_range, ttl_micros};

const FUNCTION: &str = "progress_attempts";

/// The position of the entry whose lease reaches beyond the time range (counting from one), and the time it was
/// measured at, from the detail the function answers.
fn beyond_range_at(detail: &str) -> Result<(usize, i64)> {
    let (position, now) = detail
        .split_once(':')
        .ok_or_else(|| unexpected(FUNCTION, "the position and time of a lease"))?;
    let position = position
        .parse()
        .map_err(|_unreadable| unexpected(FUNCTION, "the position of a lease"))?;
    let now = now
        .parse()
        .map_err(|_unreadable| unexpected(FUNCTION, "the time of a lease"))?;
    Ok((position, now))
}

fn one_state_per_entry(rows: usize, entries: usize) -> Result<()> {
    if rows == entries {
        Ok(())
    } else {
        Err(unexpected(FUNCTION, "one state per heartbeat entry"))
    }
}

fn attempt_state(tag: &str, reason: Option<String>) -> Result<AttemptState> {
    match tag {
        "running" => Ok(AttemptState::Running),
        "cancel_requested" => Ok(AttemptState::CancelRequested {
            reason: reason.unwrap_or_default(),
        }),
        "gone" => Ok(AttemptState::Gone),
        _ => Err(unexpected(FUNCTION, "a known attempt state")),
    }
}

impl PostgresBackend {
    pub(crate) async fn renew_attempts(
        &self,
        entries: &[AttemptProgress],
    ) -> Result<Vec<AttemptState>> {
        let function = FUNCTION;
        let mut call_ids = Vec::with_capacity(entries.len());
        let mut branches = Vec::with_capacity(entries.len());
        let mut numbers = Vec::with_capacity(entries.len());
        let mut sessions = Vec::with_capacity(entries.len());
        let mut nodes = Vec::with_capacity(entries.len());
        let mut ttls = Vec::with_capacity(entries.len());
        let mut reported = Vec::with_capacity(entries.len());
        let mut percents: Vec<Option<i32>> = Vec::with_capacity(entries.len());
        let mut messages = Vec::with_capacity(entries.len());
        let mut report_ids = Vec::with_capacity(entries.len());
        for entry in entries {
            let attempt = &entry.attempt_ref;
            call_ids.push(attempt.call_id.to_string());
            branches.push(attempt.branch.to_string());
            numbers.push(
                i32::try_from(attempt.attempt.get())
                    .map_err(|_beyond| unexpected(function, "an attempt number in range"))?,
            );
            sessions.push(entry.session_id.to_string());
            nodes.push(entry.node_id.to_string());
            ttls.push(ttl_micros(entry.lease_ttl, function)?);
            reported.push(entry.progress.is_some());
            percents.push(
                entry
                    .progress
                    .as_ref()
                    .and_then(|reported| reported.progress.percent)
                    .and_then(|percent| i32::try_from(percent).ok()),
            );
            messages.push(
                entry
                    .progress
                    .as_ref()
                    .map_or_else(String::new, |reported| reported.progress.message.clone()),
            );
            report_ids.push(
                entry
                    .progress
                    .as_ref()
                    .map_or(0, |reported| reported.id.get())
                    .to_string(),
            );
        }
        let rows = self
            .mutate(
                function,
                &[
                    (&call_ids, Type::TEXT_ARRAY),
                    (&branches, Type::TEXT_ARRAY),
                    (&numbers, Type::INT4_ARRAY),
                    (&sessions, Type::TEXT_ARRAY),
                    (&nodes, Type::TEXT_ARRAY),
                    (&ttls, Type::INT8_ARRAY),
                    (&reported, Type::BOOL_ARRAY),
                    (&percents, Type::INT4_ARRAY),
                    (&messages, Type::TEXT_ARRAY),
                    (&report_ids, Type::TEXT_ARRAY),
                ],
            )
            .await?;
        if let Some(first) = rows.first()
            && column::<String>(first, 0)? == "beyond_time_range"
        {
            let detail: String = column(first, 1)?;
            let (position, now) = beyond_range_at(&detail)?;
            let lease_ttl = position
                .checked_sub(1)
                .and_then(|index| entries.get(index))
                .map(|entry| entry.lease_ttl)
                .ok_or_else(|| unexpected(function, "the position of an entry"))?;
            return Err(beyond_range(now, lease_ttl)?);
        }
        one_state_per_entry(rows.len(), entries.len())?;
        rows.iter()
            .map(|row| {
                attempt_state(
                    &column::<String>(row, 0)?,
                    column::<Option<String>>(row, 1)?,
                )
            })
            .collect()
    }
}

#[cfg(test)]
#[path = "attempt_progress_test.rs"]
mod attempt_progress_test;
