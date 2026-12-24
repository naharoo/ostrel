use std::num::NonZeroU32;

use ostrel_backend::types::{Channel, Event};

use crate::schema::SchemaName;

pub(crate) const NOTICE_CHANNELS: u32 = 16;
pub(crate) const MAX_NOTICE_BYTES: usize = 7999;

pub(crate) fn notice_prefix(_schema: &SchemaName) -> String {
    String::new()
}

pub(crate) fn notice_channel(_prefix: &str, _index: u32) -> String {
    String::new()
}

pub(crate) fn listen_indexes(
    _connection: usize,
    _connections: NonZeroU32,
) -> impl Iterator<Item = u32> {
    std::iter::empty()
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum NotifyError {
    #[error("channel {channel} does not carry {event:?}")]
    NotCarried { channel: Channel, event: Box<Event> },
    #[error("a notice of {bytes} bytes is longer than the {most} bytes Postgres takes")]
    TooLong { bytes: usize, most: usize },
}

pub(crate) fn record(_channel: &Channel, _event: &Event) -> Result<(String, String), NotifyError> {
    Err(NotifyError::TooLong { bytes: 0, most: 0 })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Notice {
    pub(crate) channel: String,
    pub(crate) event: Event,
}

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

pub(crate) fn decode(_notice: &str) -> Result<Notice, NoticeError> {
    Err(NoticeError::NoEvent)
}

#[cfg(test)]
#[path = "notices_test.rs"]
mod notices_test;
