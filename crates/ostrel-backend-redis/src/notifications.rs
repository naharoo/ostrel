use std::collections::{BTreeMap, VecDeque};
use std::convert::Infallible;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::task::{Context, Poll, Waker};

use futures_core::Stream;
use ostrel_backend::types::{CallState, Channel, Event, EventStream, QueueGroup, Seq};
use ostrel_backend::{BackendError, Result};
use ostrel_proto::identifiers::{AttemptNumber, AttemptRef};
use redis::aio::MultiplexedConnection;
use redis::{Msg, PushInfo, RedisResult};

use crate::call_record::call_state;
use crate::connection::CommandPool;
use crate::error::command_failed;
use crate::keys::Keys;

/// How many undelivered notifications a subscription holds before it drops the oldest. Notifications are hints,
/// so a subscriber that falls behind loses some and converges by polling.
const INBOX_CAPACITY: usize = 1024;

/// The node's pub/sub connection and the subscriptions it feeds. Scripts publish each notification as a JSON
/// object of text fields, tagged by `event`, on the Redis channel of its notification channel.
pub(crate) struct Notifications {
    connection: MultiplexedConnection,
    hub: Arc<Hub>,
    keys: Keys,
}

impl Notifications {
    /// Opens the pub/sub connection. Redis pushes every message to it, which the hub hands to the
    /// subscriptions of the message's channel.
    pub(crate) async fn open(pool: &CommandPool, keys: Keys) -> RedisResult<Self> {
        let hub = Arc::new(Hub::default());
        let receiving = Arc::clone(&hub);
        let connection = pool
            .open_push_connection(move |push: PushInfo| {
                receiving.receive(push);
                Ok::<(), Infallible>(())
            })
            .await?;
        Ok(Self {
            connection,
            hub,
            keys,
        })
    }

    /// A stream of the events published on `channels` from now on.
    pub(crate) async fn subscribe(&self, channels: &[Channel]) -> Result<EventStream> {
        if channels.is_empty() {
            return Err(BackendError::Invalid {
                detail: "a subscription needs at least one channel".to_owned(),
            });
        }
        let names: Vec<String> = channels
            .iter()
            .map(|channel| self.keys.channel(channel))
            .collect();
        let subscription = Arc::new(Subscription {
            channels: names.clone(),
            inbox: Mutex::new(Inbox::default()),
        });
        self.hub.add(&subscription);
        self.connection
            .clone()
            .subscribe(&names)
            .await
            .map_err(command_failed)?;
        Ok(Box::pin(Subscriber(subscription)))
    }
}

/// The open subscriptions. A subscription closes when its stream is dropped.
#[derive(Debug, Default)]
struct Hub {
    subscriptions: Mutex<Vec<Weak<Subscription>>>,
}

impl Hub {
    /// The list holds only weak references, which a panic cannot leave inconsistent, so a poisoned list is used
    /// as it is.
    fn subscriptions(&self) -> MutexGuard<'_, Vec<Weak<Subscription>>> {
        self.subscriptions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn add(&self, subscription: &Arc<Subscription>) {
        self.subscriptions().push(Arc::downgrade(subscription));
    }

    /// Delivers a published message to the subscriptions of its channel. Anything else Redis pushes, such as
    /// subscription confirmations, carries no event.
    fn receive(&self, push: PushInfo) {
        let Some(message) = Msg::from_push_info(push) else {
            return;
        };
        let channel = message.get_channel_name();
        match decode_event(message.get_payload_bytes()) {
            Ok(event) => self.publish(channel, &event),
            Err(error) => tracing::warn!(
                channel,
                error = %error,
                "dropped a notification the Redis backend cannot read"
            ),
        }
    }

    fn publish(&self, channel: &str, event: &Event) {
        self.subscriptions().retain(|subscription| {
            let Some(subscription) = subscription.upgrade() else {
                return false;
            };
            if subscription.channels.iter().any(|name| name == channel) {
                subscription.deliver(event);
            }
            true
        });
    }
}

/// Why a published message is not a notification.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum EventPayloadError {
    #[error("the payload is not a JSON object of text fields")]
    NotFields,
    #[error("the payload has no `{field}` field")]
    MissingField { field: &'static str },
    #[error("the `{field}` field {value:?} is invalid")]
    InvalidField { field: &'static str, value: String },
    #[error("{event:?} is not an event the Redis backend publishes")]
    UnknownEvent { event: String },
}

/// Reads a notification as scripts publish it.
pub(crate) fn decode_event(payload: &[u8]) -> Result<Event, EventPayloadError> {
    let fields: BTreeMap<String, String> =
        serde_json::from_slice(payload).map_err(|_not_fields| EventPayloadError::NotFields)?;
    let event = field(&fields, "event")?;
    match event {
        "ContractsChanged" => Ok(Event::ContractsChanged {
            seq: Seq::from(parsed::<u64>(&fields, "seq")?),
        }),
        "MembershipChanged" => Ok(Event::MembershipChanged {
            op: parsed(&fields, "op")?,
        }),
        "Enqueued" => Ok(Event::Enqueued {
            op: parsed(&fields, "op")?,
            group: queue_group(&fields)?,
        }),
        "CallChanged" => Ok(Event::CallChanged {
            call_id: parsed(&fields, "call_id")?,
            state: state(&fields)?,
        }),
        "CancelAttempt" => Ok(Event::CancelAttempt {
            attempt: AttemptRef {
                call_id: parsed(&fields, "call_id")?,
                branch: parsed(&fields, "branch")?,
                attempt: attempt_number(&fields)?,
            },
            reason: field(&fields, "reason")?.to_owned(),
        }),
        _ => Err(EventPayloadError::UnknownEvent {
            event: event.to_owned(),
        }),
    }
}

fn field<'f>(
    fields: &'f BTreeMap<String, String>,
    field: &'static str,
) -> Result<&'f str, EventPayloadError> {
    fields
        .get(field)
        .map(String::as_str)
        .ok_or(EventPayloadError::MissingField { field })
}

/// The unassigned queue's text form is `*`.
fn queue_group(fields: &BTreeMap<String, String>) -> Result<QueueGroup, EventPayloadError> {
    if field(fields, "group")? == QueueGroup::Unassigned.to_string() {
        return Ok(QueueGroup::Unassigned);
    }
    parsed(fields, "group").map(QueueGroup::Group)
}

fn attempt_number(fields: &BTreeMap<String, String>) -> Result<AttemptNumber, EventPayloadError> {
    let number: u32 = parsed(fields, "attempt")?;
    AttemptNumber::try_from(number).map_err(|_zero| EventPayloadError::InvalidField {
        field: "attempt",
        value: number.to_string(),
    })
}

fn state(fields: &BTreeMap<String, String>) -> Result<CallState, EventPayloadError> {
    let name = field(fields, "state")?;
    call_state(name).ok_or_else(|| EventPayloadError::InvalidField {
        field: "state",
        value: name.to_owned(),
    })
}

fn parsed<T: std::str::FromStr>(
    fields: &BTreeMap<String, String>,
    name: &'static str,
) -> Result<T, EventPayloadError> {
    let value = field(fields, name)?;
    value
        .parse()
        .map_err(|_invalid| EventPayloadError::InvalidField {
            field: name,
            value: value.to_owned(),
        })
}

#[derive(Debug)]
struct Subscription {
    /// The Redis channels, prefixed.
    channels: Vec<String>,
    inbox: Mutex<Inbox>,
}

#[derive(Debug, Default)]
struct Inbox {
    events: VecDeque<Event>,
    waker: Option<Waker>,
}

impl Subscription {
    /// An inbox holds only events and a waker, which a panic cannot leave inconsistent, so a poisoned inbox is
    /// used as it is.
    fn inbox(&self) -> MutexGuard<'_, Inbox> {
        self.inbox.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn deliver(&self, event: &Event) {
        let mut inbox = self.inbox();
        if inbox.events.len() == INBOX_CAPACITY {
            inbox.events.pop_front();
        }
        inbox.events.push_back(event.clone());
        if let Some(waker) = inbox.waker.take() {
            waker.wake();
        }
    }
}

struct Subscriber(Arc<Subscription>);

impl Stream for Subscriber {
    type Item = Event;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Event>> {
        let mut inbox = self.0.inbox();
        if let Some(event) = inbox.events.pop_front() {
            return Poll::Ready(Some(event));
        }
        inbox.waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

#[cfg(test)]
#[path = "notifications_test.rs"]
mod notifications_test;
