use std::num::NonZeroU32;

use ostrel_backend::types::{
    CallState, Channel, Event, QueueGroup, Seq, StreamDirection, StreamRef,
};
use ostrel_gateway_proto::identifiers::{AttemptNumber, AttemptRef};

use crate::call_record::{CALL_STATES, state_name};
use crate::schema::SchemaName;
use crate::streams::{STREAM_DIRECTIONS, direction_text};

/// How many Postgres channels carry the notices of a deployment: a name of an Ostrel channel is hashed into one of
/// them, so that the channels the adapter listens on never change while it runs.
pub(crate) const NOTICE_CHANNELS: u32 = 16;

/// The most bytes of a notice, its channel included, that `pg_notify` takes: its payload is shorter than 8000.
pub(crate) const MAX_NOTICE_BYTES: usize = 7999;

const SEPARATOR: char = '\t';

const CONTRACTS_CHANGED: &str = "ContractsChanged";
const MEMBERSHIP_CHANGED: &str = "MembershipChanged";
const ENQUEUED: &str = "Enqueued";
const CALL_CHANGED: &str = "CallChanged";
const CANCEL_ATTEMPT: &str = "CancelAttempt";
const STREAM_ACTIVITY: &str = "StreamActivity";

const SEQ: &str = "seq";
const OP: &str = "op";
const GROUP: &str = "group";
const CALL_ID: &str = "call_id";
const STATE: &str = "state";
const BRANCH: &str = "branch";
const ATTEMPT: &str = "attempt";
const REASON: &str = "reason";
const DIRECTION: &str = "direction";

/// The start of the name of every Postgres channel of the deployment in `schema`: the hash of the schema's name,
/// so that deployments that share a database never hear each other, in a name that fits the 63 bytes of a Postgres
/// identifier whatever the schema is called. The migration puts the same prefix into the function that sends the
/// notices.
pub(crate) fn notice_prefix(schema: &SchemaName) -> String {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0100_0000_01b3;
    let hash = schema.as_str().bytes().fold(OFFSET_BASIS, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(PRIME)
    });
    format!("ostrel_{hash:016x}_")
}

/// The Postgres channel `index` of the deployment whose channels start with `prefix`.
pub(crate) fn notice_channel(prefix: &str, index: u32) -> String {
    format!("{prefix}{index}")
}

/// The indexes of the Postgres channels the listen connection `connection` of `connections` listens on: every
/// connection takes the channels whose index leaves its own number when divided by the number of connections.
pub(crate) fn listen_indexes(
    connection: usize,
    connections: NonZeroU32,
) -> impl Iterator<Item = u32> {
    let count = usize::try_from(connections.get()).unwrap_or(usize::MAX);
    (0..NOTICE_CHANNELS)
        .filter(move |index| usize::try_from(*index).unwrap_or(usize::MAX) % count == connection)
}

/// An event a node sends that cannot be sent.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum NotifyError {
    #[error("channel {channel} does not carry {event:?}")]
    NotCarried { channel: Channel, event: Box<Event> },
    #[error("a notice of {bytes} bytes is longer than the {most} bytes Postgres takes")]
    TooLong { bytes: usize, most: usize },
}

impl From<NotifyError> for ostrel_backend::BackendError {
    fn from(error: NotifyError) -> Self {
        Self::Invalid {
            detail: error.to_string(),
        }
    }
}

/// The name of `channel` and what `publish_event` is given for `event`: its name and its fields, separated by
/// tabs. The reason of a cancel comes last and is read to the end of the notice, so that it may hold any text.
pub(crate) fn record(channel: &Channel, event: &Event) -> Result<(String, String), NotifyError> {
    let not_carried = || NotifyError::NotCarried {
        channel: channel.clone(),
        event: Box::new(event.clone()),
    };
    if !channel.carries(event) {
        return Err(not_carried());
    }
    let fields: Vec<String> = match event {
        Event::ContractsChanged { seq } => vec![CONTRACTS_CHANGED.to_owned(), seq.to_string()],
        Event::MembershipChanged { op } => vec![MEMBERSHIP_CHANGED.to_owned(), op.to_string()],
        Event::Enqueued { op, group } => {
            vec![ENQUEUED.to_owned(), op.to_string(), group.to_string()]
        }
        Event::CallChanged { call_id, state } => vec![
            CALL_CHANGED.to_owned(),
            call_id.to_string(),
            state_name(*state).to_owned(),
        ],
        Event::CancelAttempt { attempt, reason } => vec![
            CANCEL_ATTEMPT.to_owned(),
            attempt.call_id.to_string(),
            attempt.branch.to_string(),
            attempt.attempt.to_string(),
            reason.clone(),
        ],
        Event::StreamActivity { stream } => vec![
            STREAM_ACTIVITY.to_owned(),
            stream.call_id.to_string(),
            direction_text(stream.direction).to_owned(),
        ],
        Event::Delivery(_) => return Err(not_carried()),
    };
    let name = channel.name();
    let record = fields.join(&SEPARATOR.to_string());
    let bytes = name.len() + SEPARATOR.len_utf8() + record.len();
    if bytes > MAX_NOTICE_BYTES {
        return Err(NotifyError::TooLong {
            bytes,
            most: MAX_NOTICE_BYTES,
        });
    }
    Ok((name, record))
}

/// A notice read: the name of the Ostrel channel it was sent on and its event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Notice {
    pub(crate) channel: String,
    pub(crate) event: Event,
}

/// Why a notice is not one the adapter sent.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum NoticeError {
    #[error("the notice names no event")]
    NoEvent,
    #[error("the notice has no `{field}` field")]
    MissingField { field: &'static str },
    #[error("the `{field}` field {value:?} is invalid")]
    InvalidField { field: &'static str, value: String },
    #[error("{event:?} is not an event the Postgres backend publishes")]
    UnknownEvent { event: String },
}

/// Reads a notice as `publish_event` sends it: the channel, the event and its fields, separated by tabs.
pub(crate) fn decode(notice: &str) -> Result<Notice, NoticeError> {
    let mut parts = notice.splitn(3, SEPARATOR);
    let channel = parts.next().unwrap_or_default();
    let event = parts.next().ok_or(NoticeError::NoEvent)?;
    let fields = parts.next();
    let event = match event {
        CONTRACTS_CHANGED => Event::ContractsChanged {
            seq: Seq::from(parsed::<u64>(field(fields, 0, 1, SEQ)?, SEQ)?),
        },
        MEMBERSHIP_CHANGED => Event::MembershipChanged {
            op: parsed(field(fields, 0, 1, OP)?, OP)?,
        },
        ENQUEUED => Event::Enqueued {
            op: parsed(field(fields, 0, 2, OP)?, OP)?,
            group: queue_group(field(fields, 1, 2, GROUP)?)?,
        },
        CALL_CHANGED => Event::CallChanged {
            call_id: parsed(field(fields, 0, 2, CALL_ID)?, CALL_ID)?,
            state: state(field(fields, 1, 2, STATE)?)?,
        },
        CANCEL_ATTEMPT => Event::CancelAttempt {
            attempt: AttemptRef {
                call_id: parsed(field(fields, 0, 4, CALL_ID)?, CALL_ID)?,
                branch: parsed(field(fields, 1, 4, BRANCH)?, BRANCH)?,
                attempt: attempt_number(field(fields, 2, 4, ATTEMPT)?)?,
            },
            reason: field(fields, 3, 4, REASON)?.to_owned(),
        },
        STREAM_ACTIVITY => Event::StreamActivity {
            stream: StreamRef {
                call_id: parsed(field(fields, 0, 2, CALL_ID)?, CALL_ID)?,
                direction: direction(field(fields, 1, 2, DIRECTION)?)?,
            },
        },
        _ => {
            return Err(NoticeError::UnknownEvent {
                event: event.to_owned(),
            });
        }
    };
    Ok(Notice {
        channel: channel.to_owned(),
        event,
    })
}

/// Field `index` of the `count` fields after the event's name. The last of them is the rest of the notice, so that
/// it may hold a separator itself.
fn field<'n>(
    fields: Option<&'n str>,
    index: usize,
    count: usize,
    name: &'static str,
) -> Result<&'n str, NoticeError> {
    fields
        .and_then(|rest| rest.splitn(count, SEPARATOR).nth(index))
        .ok_or(NoticeError::MissingField { field: name })
}

fn parsed<T: std::str::FromStr>(text: &str, name: &'static str) -> Result<T, NoticeError> {
    text.parse().map_err(|_invalid| NoticeError::InvalidField {
        field: name,
        value: text.to_owned(),
    })
}

fn queue_group(text: &str) -> Result<QueueGroup, NoticeError> {
    if text == QueueGroup::Unassigned.to_string() {
        return Ok(QueueGroup::Unassigned);
    }
    parsed(text, GROUP).map(QueueGroup::Group)
}

fn attempt_number(text: &str) -> Result<AttemptNumber, NoticeError> {
    let number: u32 = parsed(text, ATTEMPT)?;
    AttemptNumber::try_from(number).map_err(|_zero| NoticeError::InvalidField {
        field: ATTEMPT,
        value: text.to_owned(),
    })
}

fn state(text: &str) -> Result<CallState, NoticeError> {
    CALL_STATES
        .into_iter()
        .find(|state| state_name(*state) == text)
        .ok_or_else(|| NoticeError::InvalidField {
            field: STATE,
            value: text.to_owned(),
        })
}

fn direction(text: &str) -> Result<StreamDirection, NoticeError> {
    STREAM_DIRECTIONS
        .into_iter()
        .find(|direction| direction_text(*direction) == text)
        .ok_or_else(|| NoticeError::InvalidField {
            field: DIRECTION,
            value: text.to_owned(),
        })
}

#[cfg(test)]
#[path = "notices_test.rs"]
mod notices_test;
