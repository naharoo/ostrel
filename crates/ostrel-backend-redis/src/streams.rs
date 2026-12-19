use bytes::Bytes;
use ostrel_backend::types::{AppendResult, StreamDirection, StreamItem, StreamRef, StreamState};
use ostrel_backend::{BackendError, Result};
use ostrel_gateway_proto::identifiers::CallId;
use redis::Value;

use crate::error::RedisBackendError;
use crate::reply::Fields;
use crate::scripts::{ScriptArgs, ScriptName};
use crate::ttl::MAX_EXACT_INTEGER;

/// The most a script holds of a seq, a grant or a count exactly, as a number.
const EXACT_LIMIT: u64 = MAX_EXACT_INTEGER.unsigned_abs();

/// Why a stream method is refused, by the adapter before it runs a script or by the script that found the call
/// or the channel unusable.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum StreamsError {
    #[error("{what} {value} is beyond what the Redis backend holds exactly, {EXACT_LIMIT}")]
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
    #[error("the idle timeout of call {call_id} ends beyond the backend time range")]
    IdleBeyondRange { call_id: CallId },
}

impl From<StreamsError> for BackendError {
    fn from(error: StreamsError) -> Self {
        Self::Invalid {
            detail: error.to_string(),
        }
    }
}

fn direction_text(direction: StreamDirection) -> &'static str {
    match direction {
        StreamDirection::Up => "up",
        StreamDirection::Down => "down",
    }
}

fn exact(what: &'static str, value: u64) -> Result<u64, StreamsError> {
    if value > EXACT_LIMIT {
        return Err(StreamsError::BeyondRange { what, value });
    }
    Ok(value)
}

fn channel_args(stream: &StreamRef) -> ScriptArgs {
    ScriptArgs::new()
        .text(stream.call_id)
        .text(direction_text(stream.direction))
}

/// The refusal a script replies with, when `tag` is one.
fn refusal(tag: &str, stream: &StreamRef) -> Option<StreamsError> {
    let call_id = stream.call_id;
    match tag {
        "unknown" => Some(StreamsError::UnknownCall { call_id }),
        "not_streaming" => Some(StreamsError::NotStreaming { call_id }),
        "no_channel" => Some(StreamsError::NoSuchChannel {
            call_id,
            direction: stream.direction,
        }),
        "idle_beyond_time_range" => Some(StreamsError::IdleBeyondRange { call_id }),
        _ => None,
    }
}

/// The script's tag, or the refusal it replied with.
fn tag_or_refusal(reply: &mut Fields, stream: &StreamRef) -> Result<String> {
    let tag = reply.text()?;
    match refusal(&tag, stream) {
        Some(refused) => Err(refused.into()),
        None => Ok(tag),
    }
}

/// The call ids a `calls:node` set holds, by call id; one that is no call id is a reply the adapter does not
/// understand.
pub(crate) fn node_calls(members: &[String]) -> Result<Vec<CallId>> {
    let mut calls = members
        .iter()
        .map(|member| {
            member.parse::<CallId>().map_err(|_unparsable| {
                BackendError::from(RedisBackendError::UnexpectedReply {
                    script: "calls:node",
                    expected: "a call id",
                    found: format!("{member:?}"),
                })
            })
        })
        .collect::<Result<Vec<_>>>()?;
    calls.sort();
    Ok(calls)
}

/// The arguments of a grant: the channel and the cumulative values to raise it to.
pub(crate) fn grant_args(
    stream: &StreamRef,
    granted_seq: u64,
    granted_bytes: u64,
) -> Result<ScriptArgs, StreamsError> {
    Ok(channel_args(stream)
        .text(exact("a granted seq", granted_seq)?)
        .text(exact("granted bytes", granted_bytes)?))
}

/// Reads the `grant` script's reply: `ok`.
pub(crate) fn granted(stream: &StreamRef, reply: Value) -> Result<()> {
    let mut reply = Fields::new(ScriptName::Grant, reply)?;
    let tag = tag_or_refusal(&mut reply, stream)?;
    if tag != "ok" {
        return Err(reply.unknown_tag(&tag));
    }
    reply.finish()
}

pub(crate) fn state_args(stream: &StreamRef) -> ScriptArgs {
    channel_args(stream)
}

/// Reads the `stream_state` script's reply: `state` and the granted seq and bytes, the last seq, the bytes
/// appended, and whether the channel is closed and whether the call ended, each a number or `0` and `1`.
pub(crate) fn state(stream: &StreamRef, reply: Value) -> Result<StreamState> {
    let mut reply = Fields::new(ScriptName::StreamState, reply)?;
    let tag = tag_or_refusal(&mut reply, stream)?;
    if tag != "state" {
        return Err(reply.unknown_tag(&tag));
    }
    let state = StreamState {
        granted_seq: reply.number()?,
        granted_bytes: reply.number()?,
        last_seq: reply.number()?,
        cum_bytes: reply.number()?,
        closed: reply.int()? == 1,
        call_terminal: reply.int()? == 1,
    };
    reply.finish()?;
    Ok(state)
}

/// The arguments of an append: the channel, the kind of entry, its seq and its payload (none for an end
/// marker).
pub(crate) fn append_args(
    stream: &StreamRef,
    item: &StreamItem,
) -> Result<ScriptArgs, StreamsError> {
    Ok(match item {
        StreamItem::Item {
            seq,
            payload,
            charged,
        } => channel_args(stream)
            .text("item")
            .text(exact("a seq", *seq)?)
            .bytes(payload)
            .text(charged),
        StreamItem::End { seq } => channel_args(stream)
            .text("end")
            .text(exact("a seq", *seq)?)
            .bytes(&[])
            .text(0),
    })
}

/// Reads the `append` script's reply: `ok`, `duplicate`, `no_credit`, `conflict` or `closed`.
pub(crate) fn appended(stream: &StreamRef, reply: Value) -> Result<AppendResult> {
    let mut reply = Fields::new(ScriptName::Append, reply)?;
    let tag = tag_or_refusal(&mut reply, stream)?;
    let result = match tag.as_str() {
        "ok" => AppendResult::Ok,
        "duplicate" => AppendResult::Duplicate,
        "no_credit" => AppendResult::NoCredit,
        "conflict" => AppendResult::SeqConflict,
        "closed" => AppendResult::Closed,
        _ => return Err(reply.unknown_tag(&tag)),
    };
    reply.finish()?;
    Ok(result)
}

/// The arguments of a read: the channel, the first seq to read and the most entries to return.
pub(crate) fn read_args(
    stream: &StreamRef,
    from_seq: u64,
    max: u32,
) -> Result<ScriptArgs, StreamsError> {
    if from_seq == 0 {
        return Err(StreamsError::ReadFromZero);
    }
    if max == 0 {
        return Err(StreamsError::ReadOfNothing);
    }
    Ok(channel_args(stream)
        .text(exact("a seq", from_seq)?)
        .text(max))
}

/// Reads the `stream_read` script's reply: `items` and a row of seq, `item` or `end`, payload and the bytes charged
/// for each entry.
pub(crate) fn read(stream: &StreamRef, reply: Value) -> Result<Vec<StreamItem>> {
    let mut reply = Fields::new(ScriptName::StreamRead, reply)?;
    let tag = tag_or_refusal(&mut reply, stream)?;
    if tag != "items" {
        return Err(reply.unknown_tag(&tag));
    }
    reply
        .rows()?
        .into_iter()
        .map(|mut row| {
            let seq: u64 = row.number()?;
            let kind = row.text()?;
            let payload: Bytes = row.bytes()?;
            let charged: u64 = row.number()?;
            let item = match kind.as_str() {
                "item" => StreamItem::Item {
                    seq,
                    payload,
                    charged,
                },
                "end" => StreamItem::End { seq },
                _ => return Err(row.unknown_tag(&kind)),
            };
            row.finish()?;
            Ok(item)
        })
        .collect()
}

#[cfg(test)]
#[path = "streams_test.rs"]
mod streams_test;
