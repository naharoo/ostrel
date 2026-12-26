use std::time::Duration;

use ostrel_backend::types::{AppendResult, StreamDirection, StreamItem, StreamRef, StreamState};
use ostrel_backend::{BackendError, Result};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_values::NodeId;
use postgres_types::Type;

use crate::backend::PostgresBackend;
use crate::functions::{column, only_row, parse_stored, unexpected, within};
use crate::ttl::beyond_range;

/// How long the channels of a call that ended are kept.
pub(crate) const STREAM_RETENTION: Duration = Duration::from_secs(60);

/// The largest seq, grant or charge a channel holds, as a number the database stores.
const LARGEST: u64 = i64::MAX.unsigned_abs();

/// Why a stream method is refused, before it runs or by the function that found the call or the channel unusable.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum StreamsError {
    #[error("{what} {value} is beyond what the Postgres backend holds, {LARGEST}")]
    BeyondRange { what: &'static str, value: u64 },
    #[error("a read starts at seq 1 or later")]
    ReadFromZero,
    #[error("a read of no items reads nothing")]
    ReadOfNothing,
    #[error("call {call_id} is unknown")]
    UnknownCall { call_id: CallId },
    #[error("call {call_id} is not a streaming call")]
    NotStreaming { call_id: CallId },
    #[error("call {call_id} has no {direction:?} channel")]
    NoSuchChannel {
        call_id: CallId,
        direction: StreamDirection,
    },
}

impl From<StreamsError> for BackendError {
    fn from(error: StreamsError) -> Self {
        Self::Invalid {
            detail: error.to_string(),
        }
    }
}

/// Both directions of a stream channel.
pub(crate) const STREAM_DIRECTIONS: [StreamDirection; 2] =
    [StreamDirection::Up, StreamDirection::Down];

/// The text a direction is stored and sent as.
pub(crate) const fn direction_text(direction: StreamDirection) -> &'static str {
    match direction {
        StreamDirection::Up => "up",
        StreamDirection::Down => "down",
    }
}

fn stored(what: &'static str, value: u64) -> Result<i64, StreamsError> {
    i64::try_from(value).map_err(|_beyond| StreamsError::BeyondRange { what, value })
}

/// The refusal a function answered with, when `tag` is one.
fn refusal(tag: &str, stream: &StreamRef) -> Option<StreamsError> {
    let call_id = stream.call_id;
    match tag {
        "unknown" => Some(StreamsError::UnknownCall { call_id }),
        "not_streaming" => Some(StreamsError::NotStreaming { call_id }),
        "no_channel" => Some(StreamsError::NoSuchChannel {
            call_id,
            direction: stream.direction,
        }),
        _ => None,
    }
}

fn append_result(tag: &str) -> Option<AppendResult> {
    match tag {
        "ok" => Some(AppendResult::Ok),
        "duplicate" => Some(AppendResult::Duplicate),
        "no_credit" => Some(AppendResult::NoCredit),
        "conflict" => Some(AppendResult::SeqConflict),
        "closed" => Some(AppendResult::Closed),
        _ => None,
    }
}

impl PostgresBackend {
    pub(crate) async fn grant_stream(
        &self,
        stream: &StreamRef,
        granted_seq: u64,
        granted_bytes: u64,
    ) -> Result<()> {
        let function = "stream_grant";
        let granted_seq = stored("a granted seq", granted_seq)?;
        let granted_bytes = stored("granted bytes", granted_bytes)?;
        let rows = self
            .mutate(
                function,
                &[
                    (&stream.call_id.to_string(), Type::TEXT),
                    (&direction_text(stream.direction), Type::TEXT),
                    (&granted_seq, Type::INT8),
                    (&granted_bytes, Type::INT8),
                ],
            )
            .await?;
        let tag: String = column(only_row(&rows, function)?, 0)?;
        match refusal(&tag, stream) {
            Some(refused) => Err(refused.into()),
            None if tag == "ok" => Ok(()),
            None => Err(unexpected(function, "a known outcome")),
        }
    }

    pub(crate) async fn state_of_stream(&self, stream: &StreamRef) -> Result<StreamState> {
        let function = "stream_status";
        let rows = self
            .read(
                function,
                &[
                    (&stream.call_id.to_string(), Type::TEXT),
                    (&direction_text(stream.direction), Type::TEXT),
                ],
            )
            .await?;
        let Some(row) = rows.first() else {
            return Err(StreamsError::UnknownCall {
                call_id: stream.call_id,
            }
            .into());
        };
        let tag: String = column(row, 0)?;
        if let Some(refused) = refusal(&tag, stream) {
            return Err(refused.into());
        }
        if tag != "state" {
            return Err(unexpected(function, "a known outcome"));
        }
        Ok(StreamState {
            granted_seq: within(column(row, 1)?, function)?,
            granted_bytes: within(column(row, 2)?, function)?,
            last_seq: within(column(row, 3)?, function)?,
            cum_bytes: within(column(row, 4)?, function)?,
            closed: column(row, 5)?,
            call_terminal: column(row, 6)?,
        })
    }

    pub(crate) async fn append_to_stream(
        &self,
        stream: &StreamRef,
        item: &StreamItem,
    ) -> Result<AppendResult> {
        let function = "stream_append";
        let (is_end, seq, payload, charged): (bool, u64, Option<&[u8]>, u64) = match item {
            StreamItem::Item {
                seq,
                payload,
                charged,
            } => (false, *seq, Some(payload.as_ref()), *charged),
            StreamItem::End { seq } => (true, *seq, None, 0),
        };
        let seq = stored("a seq", seq)?;
        let charged = stored("a charge", charged)?;
        let rows = self
            .mutate(
                function,
                &[
                    (&stream.call_id.to_string(), Type::TEXT),
                    (&direction_text(stream.direction), Type::TEXT),
                    (&is_end, Type::BOOL),
                    (&seq, Type::INT8),
                    (&payload, Type::BYTEA),
                    (&charged, Type::INT8),
                ],
            )
            .await?;
        let row = only_row(&rows, function)?;
        let tag: String = column(row, 0)?;
        if let Some(refused) = refusal(&tag, stream) {
            return Err(refused.into());
        }
        if tag == "idle_beyond_range" {
            let idle: i64 = column(row, 2)?;
            return Err(beyond_range(
                column(row, 1)?,
                Duration::from_micros(within(idle, function)?),
            )?);
        }
        append_result(&tag).ok_or_else(|| unexpected(function, "a known outcome"))
    }

    pub(crate) async fn read_from_stream(
        &self,
        stream: &StreamRef,
        from_seq: u64,
        max: u32,
    ) -> Result<Vec<StreamItem>> {
        let function = "stream_read";
        if from_seq == 0 {
            return Err(StreamsError::ReadFromZero.into());
        }
        if max == 0 {
            return Err(StreamsError::ReadOfNothing.into());
        }
        let from_seq = stored("a seq", from_seq)?;
        let rows = self
            .mutate(
                function,
                &[
                    (&stream.call_id.to_string(), Type::TEXT),
                    (&direction_text(stream.direction), Type::TEXT),
                    (&from_seq, Type::INT8),
                    (&i64::from(max), Type::INT8),
                ],
            )
            .await?;
        let mut items = Vec::new();
        for row in &rows {
            let tag: String = column(row, 0)?;
            if let Some(refused) = refusal(&tag, stream) {
                return Err(refused.into());
            }
            if tag != "item" {
                return Err(unexpected(function, "a known outcome"));
            }
            let seq = within(column(row, 1)?, function)?;
            items.push(match column::<Option<Vec<u8>>>(row, 2)? {
                Some(payload) => StreamItem::Item {
                    seq,
                    payload: payload.into(),
                    charged: within(column(row, 3)?, function)?,
                },
                None => StreamItem::End { seq },
            });
        }
        Ok(items)
    }

    pub(crate) async fn calls_streaming_on(&self, node_id: &NodeId) -> Result<Vec<CallId>> {
        let function = "streaming_calls_of";
        let rows = self
            .read(function, &[(&node_id.to_string(), Type::TEXT)])
            .await?;
        let mut calls = rows
            .iter()
            .map(|row| parse_stored::<CallId>(&column::<String>(row, 0)?, function))
            .collect::<Result<Vec<_>>>()?;
        calls.sort();
        Ok(calls)
    }

    pub(crate) async fn sweep_streams(&self, batch: u32) -> Result<u64> {
        let function = "sweep_streams";
        let retention = i64::try_from(STREAM_RETENTION.as_micros())
            .map_err(|_beyond| unexpected(function, "a retention in range"))?;
        let rows = self
            .mutate(
                function,
                &[(&i64::from(batch), Type::INT8), (&retention, Type::INT8)],
            )
            .await?;
        within(column(only_row(&rows, function)?, 0)?, function)
    }
}

#[cfg(test)]
#[path = "streams_test.rs"]
mod streams_test;
