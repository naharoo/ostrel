use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::convert::Infallible;
use std::num::NonZeroU32;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use futures_core::Stream;
use ostrel_backend::types::{
    CallState, Channel, Delivery, Event, EventStream, INBOX_CAPACITY, QueueGroup, Seq,
    StreamDirection, StreamRef,
};
use ostrel_backend::{BackendError, Result};
use ostrel_gateway_proto::identifiers::{AttemptNumber, AttemptRef};
use redis::aio::MultiplexedConnection;
use redis::{Msg, PushInfo, RedisResult};
use tokio::sync::{Notify, mpsc};
use tokio::task::JoinHandle;

use crate::call_record::{call_state, state_name};
use crate::connection::{CommandPool, PushConnector};
use crate::error::command_failed;
use crate::keys::Keys;
use crate::turns::Turns;

/// How long a dropped pub/sub connection waits before its second attempt to reopen, doubling after each failed one
/// up to [`LAST_REOPEN_DELAY`]. The first attempt is immediate.
const FIRST_REOPEN_DELAY: Duration = Duration::from_millis(100);
const LAST_REOPEN_DELAY: Duration = Duration::from_secs(5);

/// The node's pub/sub connections and the subscriptions they feed. Scripts publish each notification as a JSON
/// object of text fields, tagged by `event`, on the Redis channel of its notification channel. Each Redis channel
/// is subscribed on one of the connections, picked by its name.
///
/// Redis forgets a connection's subscriptions when the connection drops, and delivers nothing published until it
/// is subscribed again. Each connection is therefore reopened as soon as it drops, by a task this owns, and
/// subscribes again to every channel an open subscription holds. Subscribing, unsubscribing and resubscribing take
/// turns, so the channels Redis delivers always are the channels the subscriptions hold.
pub(crate) struct Notifications {
    connections: Arc<[Arc<PubSubConnection>]>,
    hub: Arc<Hub>,
    keys: Keys,
    changes: Arc<Turns>,
    closing: mpsc::UnboundedSender<Arc<Subscription>>,
    reopening: Box<[JoinHandle<()>]>,
    closer: JoinHandle<()>,
}

/// One pub/sub connection: absent while it is being reopened.
struct PubSubConnection {
    index: usize,
    count: NonZeroU32,
    connection: Mutex<Option<MultiplexedConnection>>,
    /// Counts the connections opened, so the drop of a connection already replaced is not mistaken for the drop of
    /// the current one.
    generation: AtomicU64,
    dropped: Notify,
}

impl PubSubConnection {
    /// Connection `index` of `count`, not open yet.
    fn new(index: usize, count: NonZeroU32) -> Arc<Self> {
        Arc::new(Self {
            index,
            count,
            connection: Mutex::new(None),
            generation: AtomicU64::new(0),
            dropped: Notify::new(),
        })
    }

    /// Signals that the connection opened as `generation` dropped, unless a later one replaced it.
    fn signal_drop(&self, generation: u64) {
        if self.generation.load(Ordering::SeqCst) == generation {
            self.dropped.notify_one();
        }
    }

    /// A connection is only ever replaced whole, which a panic cannot leave inconsistent, so a poisoned one is used
    /// as it is.
    fn current(&self) -> Option<MultiplexedConnection> {
        self.connection
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Returns once a `PING` on the current connection has failed, which a connection that is not open never does.
    /// Pings every `timeout`, the time a ping waits for its reply.
    async fn until_silent(&self, timeout: Duration) {
        loop {
            tokio::time::sleep(timeout).await;
            if let Some(mut connection) = self.current()
                && redis::cmd("PING")
                    .query_async::<()>(&mut connection)
                    .await
                    .is_err()
            {
                return;
            }
        }
    }

    fn replace(&self, connection: Option<MultiplexedConnection>) {
        *self
            .connection
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = connection;
    }

    /// The channels of `names` this connection subscribes to.
    fn own<'n>(&self, names: &'n [String]) -> Vec<&'n String> {
        names
            .iter()
            .filter(|name| connection_of(name, self.count) == self.index)
            .collect()
    }

    /// Opens a connection whose messages go to `hub` and whose drop is signalled, and subscribes it to the channels
    /// of `names` it owns.
    async fn open(
        self: &Arc<Self>,
        connector: &PushConnector,
        hub: &Arc<Hub>,
        names: &[String],
    ) -> RedisResult<()> {
        let connection = self.connect(connector, hub).await?;
        self.attach(connection, names).await
    }

    /// Opens a connection whose messages go to `hub` and whose drop is signalled, subscribed to nothing yet.
    async fn connect(
        self: &Arc<Self>,
        connector: &PushConnector,
        hub: &Arc<Hub>,
    ) -> RedisResult<MultiplexedConnection> {
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let receiving = Arc::clone(hub);
        let watched = Arc::downgrade(self);
        connector
            .open(move |push: PushInfo| {
                on_push(push, &receiving, &watched, generation);
                Ok::<(), Infallible>(())
            })
            .await
    }

    /// Subscribes a connection just opened to the channels of `names` it owns, and makes it the current one.
    async fn attach(
        &self,
        mut connection: MultiplexedConnection,
        names: &[String],
    ) -> RedisResult<()> {
        let owned = self.own(names);
        if !owned.is_empty() {
            connection.subscribe(&owned).await?;
        }
        self.replace(Some(connection));
        Ok(())
    }
}

/// Hands a message Redis pushes to `hub`, or signals the drop of the connection opened as `generation`. The
/// connection is watched weakly, so its own driver does not keep it alive.
fn on_push(push: PushInfo, hub: &Hub, watched: &Weak<PubSubConnection>, generation: u64) {
    if push.kind != redis::PushKind::Disconnection {
        hub.receive(push);
    } else if let Some(watched) = watched.upgrade() {
        watched.signal_drop(generation);
    }
}

/// Which of `count` pub/sub connections subscribes to the Redis channel `name`: FNV-1a of the name, so the choice
/// never changes while the node runs.
pub(crate) fn connection_of(name: &str, count: NonZeroU32) -> usize {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0100_0000_01b3;
    let hash = name.bytes().fold(OFFSET_BASIS, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(PRIME)
    });
    // The remainder is below `count`, so it addresses a connection that exists; were a target's `usize`
    // narrower than the remainder, the first connection would take the channel and the spread alone would suffer.
    usize::try_from(hash % u64::from(count.get())).unwrap_or(0)
}

impl Notifications {
    /// Opens `count` pub/sub connections. Redis pushes every message to them, which the hub hands to the
    /// subscriptions of the message's channel.
    pub(crate) async fn open(
        pool: &CommandPool,
        keys: Keys,
        count: NonZeroU32,
    ) -> RedisResult<Self> {
        let hub = Arc::new(Hub::default());
        let connector = pool.push_connector();
        let changes = Arc::new(Turns::new(count));
        let mut connections = Vec::new();
        // A `u32` count converts wherever a `usize` is at least 32 bits wide, which every target this project
        // builds for is; the saturated bound would only be reached on a narrower one.
        for index in 0..usize::try_from(count.get()).unwrap_or(usize::MAX) {
            let connection = PubSubConnection::new(index, count);
            connection.open(&connector, &hub, &[]).await?;
            connections.push(connection);
        }
        let reopening = connections
            .iter()
            .map(|connection| {
                tokio::spawn(keep_open(
                    Arc::clone(connection),
                    connector.clone(),
                    Arc::clone(&hub),
                    Arc::clone(&changes),
                ))
            })
            .collect();
        let connections: Arc<[Arc<PubSubConnection>]> = connections.into();
        let (closing, dropped_streams) = mpsc::unbounded_channel();
        let unsubscribing = tokio::spawn(unsubscribe_dropped(
            dropped_streams,
            Arc::clone(&connections),
            Arc::clone(&hub),
            Arc::clone(&changes),
        ));
        Ok(Self {
            connections,
            hub,
            keys,
            changes,
            closing,
            reopening,
            closer: unsubscribing,
        })
    }

    /// A stream of the events published on `channels` from now on.
    pub(crate) async fn subscribe(&self, channels: &[Channel]) -> Result<EventStream> {
        if channels.is_empty() {
            return Err(BackendError::Invalid {
                detail: "a subscription needs at least one channel".to_owned(),
            });
        }
        let names = self.names(channels);
        let subscription = Subscription::new(names.clone());
        let _turns = self.changes.of_channels(&names).await;
        self.hub.add(&subscription);
        let events = Subscriber {
            subscription,
            hub: Arc::clone(&self.hub),
            closing: self.closing.clone(),
        };
        for connection in self.connections.iter() {
            let owned = connection.own(&names);
            if owned.is_empty() {
                continue;
            }
            match connection.current() {
                Some(mut current) => current.subscribe(&owned).await.map_err(command_failed)?,
                None => events
                    .subscription
                    .deliver(&Event::Delivery(Delivery::Interrupted)),
            }
        }
        Ok(Box::pin(events))
    }

    /// Stops delivering `channels` to every open subscription, which keep their other channels and the events
    /// already delivered.
    pub(crate) async fn unsubscribe(&self, channels: &[Channel]) -> Result<()> {
        if channels.is_empty() {
            return Err(BackendError::Invalid {
                detail: "an unsubscribe needs at least one channel".to_owned(),
            });
        }
        let names = self.names(channels);
        let _turns = self.changes.of_channels(&names).await;
        self.hub.remove_channels(&names);
        for connection in self.connections.iter() {
            let owned = connection.own(&names);
            if let Some(mut current) = connection.current()
                && !owned.is_empty()
            {
                current.unsubscribe(&owned).await.map_err(command_failed)?;
            }
        }
        Ok(())
    }

    fn names(&self, channels: &[Channel]) -> Vec<String> {
        channels
            .iter()
            .map(|channel| self.keys.channel(channel))
            .collect()
    }
}

impl Drop for Notifications {
    fn drop(&mut self) {
        for task in &self.reopening {
            task.abort();
        }
        self.closer.abort();
    }
}

/// Reopens `connection` each time it drops, trying again after a growing delay until it opens, and subscribes it to
/// every channel an open subscription holds. A peer that goes silent without closing the connection (a lost host,
/// a partition) is never reported as a drop, since a subscribed connection sends nothing; so the connection is
/// also reopened once a `PING` has gone unanswered for the command timeout, which is checked every command timeout.
async fn keep_open(
    connection: Arc<PubSubConnection>,
    connector: PushConnector,
    hub: Arc<Hub>,
    changes: Arc<Turns>,
) {
    loop {
        tokio::select! {
            () = connection.dropped.notified() => tracing::warn!(
                connection = connection.index,
                "the Redis pub/sub connection dropped; reopening it"
            ),
            () = connection.until_silent(connector.command_timeout()) => tracing::warn!(
                connection = connection.index,
                "the Redis pub/sub connection stopped answering; reopening it"
            ),
        }
        connection.replace(None);
        hub.tell(&connection, Delivery::Interrupted);
        let mut delay = FIRST_REOPEN_DELAY;
        loop {
            let reopened = async {
                let fresh = connection.connect(&connector, &hub).await?;
                let _turn = changes.of_connection(connection.index).await;
                let names: Vec<String> = hub.channels().into_iter().collect();
                connection.attach(fresh, &names).await
            }
            .await;
            match reopened {
                Ok(()) => break,
                Err(error) => {
                    tracing::warn!(
                        connection = connection.index,
                        error = %error,
                        retry_in = ?delay,
                        "cannot reopen the Redis pub/sub connection"
                    );
                    tokio::time::sleep(delay).await;
                    delay = (delay * 2).min(LAST_REOPEN_DELAY);
                }
            }
        }
        hub.tell(&connection, Delivery::Resumed);
        tracing::info!(
            connection = connection.index,
            "reopened the Redis pub/sub connection"
        );
    }
}

/// Closes each subscription whose stream was dropped: a channel that no other open subscription holds is
/// unsubscribed on Redis, so the channels Redis delivers do not outgrow the ones held.
async fn unsubscribe_dropped(
    mut closed: mpsc::UnboundedReceiver<Arc<Subscription>>,
    connections: Arc<[Arc<PubSubConnection>]>,
    hub: Arc<Hub>,
    changes: Arc<Turns>,
) {
    while let Some(subscription) = closed.recv().await {
        let own_names: Vec<String> = subscription.channels().clone();
        let _turns = changes.of_channels(&own_names).await;
        let held = hub.channels();
        let names: Vec<String> = own_names
            .into_iter()
            .filter(|name| !held.contains(name))
            .collect();
        for connection in connections.iter() {
            let owned = connection.own(&names);
            if let Some(mut current) = connection.current()
                && !owned.is_empty()
                && let Err(error) = current.unsubscribe(&owned).await
            {
                tracing::warn!(error = %error, "cannot unsubscribe the channels of a dropped subscription");
            }
        }
    }
}

/// A notification a node sends: its Redis channel and its payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Published {
    pub(crate) channel: String,
    pub(crate) payload: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub(crate) enum NotifyError {
    #[error("channel {channel} does not carry {event:?}")]
    NotCarried { channel: Channel, event: Box<Event> },
}

impl From<NotifyError> for BackendError {
    fn from(error: NotifyError) -> Self {
        Self::Invalid {
            detail: error.to_string(),
        }
    }
}

/// What publishing `event` on `channel` sends, as scripts publish it; an event the channel does not carry is refused.
pub(crate) fn published(
    keys: &Keys,
    channel: &Channel,
    event: &Event,
) -> Result<Published, NotifyError> {
    if !channel.carries(event) {
        return Err(NotifyError::NotCarried {
            channel: channel.clone(),
            event: Box::new(event.clone()),
        });
    }
    let payload = encode_event(event).ok_or_else(|| NotifyError::NotCarried {
        channel: channel.clone(),
        event: Box::new(event.clone()),
    })?;
    Ok(Published {
        channel: keys.channel(channel),
        payload,
    })
}

fn address(subscription: &Arc<Subscription>) -> usize {
    Arc::as_ptr(subscription).addr()
}

/// The open subscriptions, and for each channel the ones that hold it, so that a message is handed to its
/// subscriptions without a walk of all the others. A subscription closes when its stream is dropped.
#[derive(Debug, Default)]
struct Hub {
    subscriptions: Mutex<Subscriptions>,
    #[cfg(test)]
    examined: std::sync::atomic::AtomicUsize,
}

#[derive(Debug, Default)]
struct Subscriptions {
    all: HashMap<usize, Weak<Subscription>>,
    by_channel: HashMap<String, Vec<Weak<Subscription>>>,
}

impl Hub {
    /// The lists hold only weak references, which a panic cannot leave inconsistent, so a poisoned list is used
    /// as it is.
    fn subscriptions(&self) -> MutexGuard<'_, Subscriptions> {
        self.subscriptions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn add(&self, subscription: &Arc<Subscription>) {
        let mut subscriptions = self.subscriptions();
        subscriptions
            .all
            .insert(address(subscription), Arc::downgrade(subscription));
        for channel in subscription.channels().iter() {
            let holders = subscriptions.by_channel.entry(channel.clone()).or_default();
            holders.retain(|holder| holder.strong_count() > 0);
            holders.push(Arc::downgrade(subscription));
        }
    }

    /// Forgets what the index keeps of a subscription whose stream was dropped.
    fn forget(&self, subscription: &Arc<Subscription>) {
        let mut subscriptions = self.subscriptions();
        subscriptions.all.remove(&address(subscription));
        for channel in subscription.channels().iter() {
            let Some(holders) = subscriptions.by_channel.get_mut(channel) else {
                continue;
            };
            holders.retain(|holder| {
                holder.strong_count() > 0
                    && !std::ptr::eq(holder.as_ptr(), Arc::as_ptr(subscription))
            });
            if holders.is_empty() {
                subscriptions.by_channel.remove(channel);
            }
        }
    }

    /// The subscriptions whose stream is still held; the others are forgotten.
    fn open(&self) -> Vec<Arc<Subscription>> {
        let mut subscriptions = self.subscriptions();
        subscriptions
            .all
            .retain(|_, subscription| subscription.strong_count() > 0);
        subscriptions
            .all
            .values()
            .filter_map(Weak::upgrade)
            .filter(|subscription| !subscription.is_closed())
            .collect()
    }

    /// The open subscriptions that hold `channel`.
    fn holding(&self, channel: &str) -> Vec<Arc<Subscription>> {
        let mut subscriptions = self.subscriptions();
        let Some(holders) = subscriptions.by_channel.get_mut(channel) else {
            return Vec::new();
        };
        holders.retain(|holder| holder.strong_count() > 0);
        holders
            .iter()
            .filter_map(Weak::upgrade)
            .filter(|subscription| !subscription.is_closed())
            .collect()
    }

    /// Every channel an open subscription holds.
    fn channels(&self) -> BTreeSet<String> {
        self.open()
            .iter()
            .flat_map(|subscription| subscription.channels().clone())
            .collect()
    }

    /// Stops delivering `names` to every open subscription.
    fn remove_channels(&self, names: &[String]) {
        let mut subscriptions = self.subscriptions();
        for name in names {
            for subscription in subscriptions
                .by_channel
                .remove(name)
                .into_iter()
                .flatten()
                .filter_map(|holder| holder.upgrade())
            {
                subscription.channels().retain(|channel| channel != name);
            }
        }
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

    /// Tells the subscriptions that hold a channel `connection` subscribes to how its delivery went.
    fn tell(&self, connection: &PubSubConnection, notice: Delivery) {
        for subscription in self.open() {
            if !connection.own(&subscription.channels()).is_empty() {
                subscription.deliver(&Event::Delivery(notice));
            }
        }
    }

    fn publish(&self, channel: &str, event: &Event) {
        for subscription in self.holding(channel) {
            #[cfg(test)]
            self.examined.fetch_add(1, Ordering::SeqCst);
            subscription.deliver(event);
        }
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

/// The names scripts and nodes publish events under, in their `event` field.
const CONTRACTS_CHANGED: &str = "ContractsChanged";
const MEMBERSHIP_CHANGED: &str = "MembershipChanged";
const ENQUEUED: &str = "Enqueued";
const CALL_CHANGED: &str = "CallChanged";
const CANCEL_ATTEMPT: &str = "CancelAttempt";
const STREAM_ACTIVITY: &str = "StreamActivity";

const EVENT: &str = "event";
const SEQ: &str = "seq";
const OP: &str = "op";
const GROUP: &str = "group";
const CALL_ID: &str = "call_id";
const STATE: &str = "state";
const BRANCH: &str = "branch";
const ATTEMPT: &str = "attempt";
const REASON: &str = "reason";
const DIRECTION: &str = "direction";

/// Every stream direction.
const STREAM_DIRECTIONS: [StreamDirection; 2] = [StreamDirection::Up, StreamDirection::Down];

/// The name a stream direction is published under, as its stream keys spell it.
fn direction_name(direction: StreamDirection) -> &'static str {
    match direction {
        StreamDirection::Up => "up",
        StreamDirection::Down => "down",
    }
}

/// Reads a notification as scripts publish it.
pub(crate) fn decode_event(payload: &[u8]) -> Result<Event, EventPayloadError> {
    let fields: BTreeMap<String, String> =
        serde_json::from_slice(payload).map_err(|_not_fields| EventPayloadError::NotFields)?;
    let event = field(&fields, EVENT)?;
    match event {
        CONTRACTS_CHANGED => Ok(Event::ContractsChanged {
            seq: Seq::from(parsed::<u64>(&fields, SEQ)?),
        }),
        MEMBERSHIP_CHANGED => Ok(Event::MembershipChanged {
            op: parsed(&fields, OP)?,
        }),
        ENQUEUED => Ok(Event::Enqueued {
            op: parsed(&fields, OP)?,
            group: queue_group(&fields)?,
        }),
        CALL_CHANGED => Ok(Event::CallChanged {
            call_id: parsed(&fields, CALL_ID)?,
            state: state(&fields)?,
        }),
        CANCEL_ATTEMPT => Ok(Event::CancelAttempt {
            attempt: AttemptRef {
                call_id: parsed(&fields, CALL_ID)?,
                branch: parsed(&fields, BRANCH)?,
                attempt: attempt_number(&fields)?,
            },
            reason: field(&fields, REASON)?.to_owned(),
        }),
        STREAM_ACTIVITY => Ok(Event::StreamActivity {
            stream: StreamRef {
                call_id: parsed(&fields, CALL_ID)?,
                direction: direction(&fields)?,
            },
        }),
        _ => Err(EventPayloadError::UnknownEvent {
            event: event.to_owned(),
        }),
    }
}

/// Writes a notification as scripts publish it; `None` for a delivery notice, which nothing publishes.
#[expect(
    clippy::expect_used,
    reason = "a map of text to text always serialises to JSON"
)]
pub(crate) fn encode_event(event: &Event) -> Option<Vec<u8>> {
    let fields: BTreeMap<&str, String> = match event {
        Event::ContractsChanged { seq } => BTreeMap::from([
            (EVENT, CONTRACTS_CHANGED.to_owned()),
            (SEQ, seq.to_string()),
        ]),
        Event::MembershipChanged { op } => {
            BTreeMap::from([(EVENT, MEMBERSHIP_CHANGED.to_owned()), (OP, op.to_string())])
        }
        Event::Enqueued { op, group } => BTreeMap::from([
            (EVENT, ENQUEUED.to_owned()),
            (OP, op.to_string()),
            (GROUP, group.to_string()),
        ]),
        Event::CallChanged { call_id, state } => BTreeMap::from([
            (EVENT, CALL_CHANGED.to_owned()),
            (CALL_ID, call_id.to_string()),
            (STATE, state_name(*state).to_owned()),
        ]),
        Event::CancelAttempt { attempt, reason } => BTreeMap::from([
            (EVENT, CANCEL_ATTEMPT.to_owned()),
            (CALL_ID, attempt.call_id.to_string()),
            (BRANCH, attempt.branch.to_string()),
            (ATTEMPT, attempt.attempt.to_string()),
            (REASON, reason.clone()),
        ]),
        Event::StreamActivity { stream } => BTreeMap::from([
            (EVENT, STREAM_ACTIVITY.to_owned()),
            (CALL_ID, stream.call_id.to_string()),
            (DIRECTION, direction_name(stream.direction).to_owned()),
        ]),
        Event::Delivery(_) => return None,
    };
    Some(serde_json::to_vec(&fields).expect("text fields serialise to JSON"))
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
    if field(fields, GROUP)? == QueueGroup::Unassigned.to_string() {
        return Ok(QueueGroup::Unassigned);
    }
    parsed(fields, GROUP).map(QueueGroup::Group)
}

fn attempt_number(fields: &BTreeMap<String, String>) -> Result<AttemptNumber, EventPayloadError> {
    let number: u32 = parsed(fields, ATTEMPT)?;
    AttemptNumber::try_from(number).map_err(|_zero| EventPayloadError::InvalidField {
        field: ATTEMPT,
        value: number.to_string(),
    })
}

fn state(fields: &BTreeMap<String, String>) -> Result<CallState, EventPayloadError> {
    let name = field(fields, STATE)?;
    call_state(name).ok_or_else(|| EventPayloadError::InvalidField {
        field: STATE,
        value: name.to_owned(),
    })
}

fn direction(fields: &BTreeMap<String, String>) -> Result<StreamDirection, EventPayloadError> {
    let name = field(fields, DIRECTION)?;
    STREAM_DIRECTIONS
        .into_iter()
        .find(|direction| direction_name(*direction) == name)
        .ok_or_else(|| EventPayloadError::InvalidField {
            field: DIRECTION,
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
    /// By the names Redis knows them under: the cluster's key prefix is already applied.
    channels: Mutex<Vec<String>>,
    inbox: Mutex<Inbox>,
    /// Set when the stream is dropped, from which the subscription receives and holds nothing, though its
    /// channels are unsubscribed on Redis a moment later.
    closed: AtomicBool,
}

#[derive(Debug, Default)]
struct Inbox {
    events: VecDeque<Event>,
    waker: Option<Waker>,
    /// Set when the inbox dropped its oldest event, and cleared once the holder was told.
    overflowed: bool,
}

impl Subscription {
    fn new(channels: Vec<String>) -> Arc<Self> {
        Arc::new(Self {
            channels: Mutex::new(channels),
            inbox: Mutex::new(Inbox::default()),
            closed: AtomicBool::new(false),
        })
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    /// A channel list is only ever filtered, which a panic cannot leave inconsistent, so a poisoned one is used as
    /// it is.
    fn channels(&self) -> MutexGuard<'_, Vec<String>> {
        self.channels.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// An inbox holds only events and a waker, which a panic cannot leave inconsistent, so a poisoned inbox is
    /// used as it is.
    fn inbox(&self) -> MutexGuard<'_, Inbox> {
        self.inbox.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn deliver(&self, event: &Event) {
        let mut inbox = self.inbox();
        if inbox.events.len() == INBOX_CAPACITY {
            inbox.events.pop_front();
            inbox.overflowed = true;
        }
        inbox.events.push_back(event.clone());
        if let Some(waker) = inbox.waker.take() {
            waker.wake();
        }
    }
}

/// The stream of a subscription. Dropping it closes the subscription: the node unsubscribes the channels no other
/// subscription holds.
struct Subscriber {
    subscription: Arc<Subscription>,
    hub: Arc<Hub>,
    closing: mpsc::UnboundedSender<Arc<Subscription>>,
}

impl Drop for Subscriber {
    fn drop(&mut self) {
        self.subscription.closed.store(true, Ordering::SeqCst);
        self.hub.forget(&self.subscription);
        // The receiver is gone only once the node itself was dropped, which closes every connection with it.
        let _node_dropped = self.closing.send(Arc::clone(&self.subscription));
    }
}

impl Stream for Subscriber {
    type Item = Event;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Event>> {
        let mut inbox = self.subscription.inbox();
        if let Some(event) = inbox.events.pop_front() {
            return Poll::Ready(Some(event));
        }
        if std::mem::take(&mut inbox.overflowed) {
            return Poll::Ready(Some(Event::Delivery(Delivery::Resumed)));
        }
        inbox.waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

#[cfg(test)]
#[path = "notifications_test.rs"]
mod notifications_test;
