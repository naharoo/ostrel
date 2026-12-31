use std::collections::BTreeSet;
use std::future::{Future, poll_fn};
use std::num::NonZeroU32;
use std::pin::Pin;
use std::task::{Poll, Waker};
use std::time::Duration;

use ostrel_backend::types::{INBOX_CAPACITY, StreamDirection, StreamRef};
use ostrel_gateway_proto::identifiers::OpId;

use super::*;
use crate::keys::KeyPrefix;
use crate::settings::RedisTarget;
use crate::test_support::{CapturedLog, MutableRelay, TestRedis};

const WAIT: Duration = Duration::from_secs(5);

fn create() -> OpId {
    "acme.orders.v1.Orders/Create".parse().unwrap()
}

async fn open(redis: &TestRedis, prefix: &str) -> Notifications {
    open_over(redis, prefix, 1).await
}

async fn open_over(redis: &TestRedis, prefix: &str, connections: u32) -> Notifications {
    open_at(&redis.url, prefix, connections).await
}

async fn open_at(url: &str, prefix: &str, connections: u32) -> Notifications {
    open_timing_out_after(
        url,
        prefix,
        connections,
        crate::test_support::COMMAND_TIMEOUT,
    )
    .await
}

async fn open_timing_out_after(
    url: &str,
    prefix: &str,
    connections: u32,
    timeout: Duration,
) -> Notifications {
    let pool = CommandPool::open(
        RedisTarget::standalone(url).unwrap(),
        NonZeroU32::new(1).unwrap(),
        timeout,
    )
    .await
    .unwrap();
    Notifications::open(
        &pool,
        Keys::new(KeyPrefix::new(prefix).unwrap()),
        NonZeroU32::new(connections).unwrap(),
    )
    .await
    .unwrap()
}

async fn publish(redis: &TestRedis, channel: &str, payload: &str) {
    redis::cmd("PUBLISH")
        .arg(channel)
        .arg(payload)
        .query_async::<()>(&mut redis.admin().await)
        .await
        .unwrap();
}

async fn next_event(events: &mut EventStream) -> Event {
    let next = poll_fn(|cx| events.as_mut().poll_next(cx));
    tokio::time::timeout(WAIT, next)
        .await
        .expect("a notification arrives")
        .expect("the subscription stays open")
}

/// The newest event in the inbox of the first open subscription.
fn newest_delivered(notifications: &Notifications) -> Option<Event> {
    let subscriptions = notifications.hub.subscriptions();
    let subscription = subscriptions.all.values().next()?.upgrade()?;
    subscription.inbox.queued().last().cloned()
}

#[test]
fn reads_a_contracts_change() {
    assert_eq!(
        decode_event(br#"{"event":"ContractsChanged","seq":"18446744073709551615"}"#),
        Ok(Event::ContractsChanged {
            seq: Seq::from(u64::MAX)
        })
    );
}

#[test]
fn reads_a_membership_change() {
    assert_eq!(
        decode_event(br#"{"event":"MembershipChanged","op":"acme.orders.v1.Orders\/Create"}"#),
        Ok(Event::MembershipChanged { op: create() })
    );
}

#[test]
fn reads_an_enqueued_invocation_of_a_group_queue_or_the_unassigned_queue() {
    assert_eq!(
        decode_event(
            br#"{"event":"Enqueued","op":"acme.orders.v1.Orders\/Create","group":"default"}"#
        ),
        Ok(Event::Enqueued {
            op: create(),
            group: QueueGroup::Group("default".parse().unwrap()),
        })
    );
    assert_eq!(
        decode_event(br#"{"event":"Enqueued","op":"acme.orders.v1.Orders\/Create","group":"*"}"#),
        Ok(Event::Enqueued {
            op: create(),
            group: QueueGroup::Unassigned,
        })
    );
}

#[test]
fn reads_a_call_change() {
    let call_id = ostrel_gateway_proto::identifiers::CallId::generate();
    let payload = format!(r#"{{"event":"CallChanged","call_id":"{call_id}","state":"QUEUED"}}"#);

    assert_eq!(
        decode_event(payload.as_bytes()),
        Ok(Event::CallChanged {
            call_id,
            state: CallState::Queued,
        })
    );
}

#[test]
fn reads_a_cancel_of_an_attempt() {
    let call_id = ostrel_gateway_proto::identifiers::CallId::generate();
    let payload = format!(
        r#"{{"event":"CancelAttempt","call_id":"{call_id}","branch":"","attempt":"2","reason":"caller gave up"}}"#
    );

    assert_eq!(
        decode_event(payload.as_bytes()),
        Ok(Event::CancelAttempt {
            attempt: AttemptRef {
                call_id,
                branch: ostrel_gateway_proto::identifiers::Branch::Unicast,
                attempt: AttemptNumber::try_from(2).unwrap(),
            },
            reason: "caller gave up".to_owned(),
        })
    );
}

#[test]
fn a_cancel_of_an_attempt_with_an_invalid_attempt_is_no_event() {
    let call_id = ostrel_gateway_proto::identifiers::CallId::generate();
    let cancel = |branch: &str, attempt: &str| {
        format!(
            r#"{{"event":"CancelAttempt","call_id":"{call_id}","branch":"{branch}","attempt":"{attempt}","reason":"r"}}"#
        )
    };
    let cases = [
        (cancel("", "0"), "attempt", "0"),
        (cancel("", "first"), "attempt", "first"),
        (cancel("not a group", "1"), "branch", "not a group"),
    ];

    for (payload, field, value) in cases {
        assert_eq!(
            decode_event(payload.as_bytes()),
            Err(EventPayloadError::InvalidField {
                field,
                value: value.to_owned(),
            })
        );
    }
    assert_eq!(
        decode_event(
            format!(
                r#"{{"event":"CancelAttempt","call_id":"{call_id}","branch":"","attempt":"1"}}"#
            )
            .as_bytes()
        ),
        Err(EventPayloadError::MissingField { field: "reason" })
    );
}

#[test]
fn a_queue_or_call_change_with_an_invalid_field_is_no_event() {
    let call_id = ostrel_gateway_proto::identifiers::CallId::generate();
    let cases = [
        (
            br#"{"event":"Enqueued","op":"acme.orders.v1.Orders\/Create","group":"not a group"}"#
                .to_vec(),
            "group",
            "not a group",
        ),
        (
            br#"{"event":"CallChanged","call_id":"c_x","state":"QUEUED"}"#.to_vec(),
            "call_id",
            "c_x",
        ),
        (
            format!(r#"{{"event":"CallChanged","call_id":"{call_id}","state":"queued"}}"#)
                .into_bytes(),
            "state",
            "queued",
        ),
    ];

    for (payload, field, value) in cases {
        assert_eq!(
            decode_event(&payload),
            Err(EventPayloadError::InvalidField {
                field,
                value: value.to_owned(),
            })
        );
    }
}

#[test]
fn a_payload_that_is_not_an_object_of_text_fields_is_no_event() {
    for payload in [
        &b"not json"[..],
        br#"["ContractsChanged"]"#,
        br#"{"event":"ContractsChanged","seq":1}"#,
    ] {
        assert_eq!(decode_event(payload), Err(EventPayloadError::NotFields));
    }
}

#[test]
fn a_payload_without_its_fields_is_no_event() {
    assert_eq!(
        decode_event(br#"{"seq":"1"}"#),
        Err(EventPayloadError::MissingField { field: "event" })
    );
    assert_eq!(
        decode_event(br#"{"event":"ContractsChanged"}"#),
        Err(EventPayloadError::MissingField { field: "seq" })
    );
    assert_eq!(
        decode_event(br#"{"event":"MembershipChanged"}"#),
        Err(EventPayloadError::MissingField { field: "op" })
    );
}

#[test]
fn a_payload_with_an_invalid_field_is_no_event() {
    assert_eq!(
        decode_event(br#"{"event":"ContractsChanged","seq":"-1"}"#),
        Err(EventPayloadError::InvalidField {
            field: "seq",
            value: "-1".to_owned()
        })
    );
    assert_eq!(
        decode_event(br#"{"event":"MembershipChanged","op":"no-slash"}"#),
        Err(EventPayloadError::InvalidField {
            field: "op",
            value: "no-slash".to_owned()
        })
    );
}

#[test]
fn an_event_the_adapter_does_not_publish_is_no_event() {
    assert_eq!(
        decode_event(br#"{"event":"Teleported"}"#),
        Err(EventPayloadError::UnknownEvent {
            event: "Teleported".to_owned()
        })
    );
}

#[test]
fn a_payload_error_says_what_is_wrong() {
    let cases = [
        (
            EventPayloadError::NotFields,
            "the payload is not a JSON object of text fields",
        ),
        (
            EventPayloadError::MissingField { field: "seq" },
            "the payload has no `seq` field",
        ),
        (
            EventPayloadError::InvalidField {
                field: "seq",
                value: "x".to_owned(),
            },
            "the `seq` field \"x\" is invalid",
        ),
        (
            EventPayloadError::UnknownEvent {
                event: "Teleported".to_owned(),
            },
            "\"Teleported\" is not an event the Redis backend publishes",
        ),
    ];

    for (error, message) in cases {
        assert_eq!(error.to_string(), message);
    }
}

#[tokio::test]
async fn a_subscription_receives_the_events_published_on_its_channels_under_the_prefix() {
    let redis = TestRedis::start().await;
    let notifications = open(&redis, "test:").await;
    let mut events = notifications
        .subscribe(&[Channel::Contracts, Channel::Membership])
        .await
        .unwrap();

    publish(
        &redis,
        "test:contracts",
        r#"{"event":"ContractsChanged","seq":"1"}"#,
    )
    .await;
    publish(
        &redis,
        "test:membership",
        r#"{"event":"MembershipChanged","op":"acme.orders.v1.Orders/Create"}"#,
    )
    .await;

    assert_eq!(
        next_event(&mut events).await,
        Event::ContractsChanged { seq: Seq::from(1) }
    );
    assert_eq!(
        next_event(&mut events).await,
        Event::MembershipChanged { op: create() }
    );
}

#[tokio::test]
async fn a_subscription_receives_nothing_from_other_channels_or_other_prefixes() {
    let redis = TestRedis::start().await;
    let notifications = open(&redis, "test:").await;
    let mut events = notifications
        .subscribe(&[Channel::Contracts])
        .await
        .unwrap();
    let _membership = notifications
        .subscribe(&[Channel::Membership])
        .await
        .unwrap();

    publish(
        &redis,
        "other:contracts",
        r#"{"event":"ContractsChanged","seq":"1"}"#,
    )
    .await;
    publish(
        &redis,
        "test:membership",
        r#"{"event":"ContractsChanged","seq":"2"}"#,
    )
    .await;
    publish(
        &redis,
        "test:contracts",
        r#"{"event":"ContractsChanged","seq":"3"}"#,
    )
    .await;

    assert_eq!(
        next_event(&mut events).await,
        Event::ContractsChanged { seq: Seq::from(3) }
    );
}

#[tokio::test]
async fn every_subscription_of_a_channel_receives_its_events() {
    let redis = TestRedis::start().await;
    let notifications = open(&redis, "test:").await;
    let mut first = notifications
        .subscribe(&[Channel::Contracts])
        .await
        .unwrap();
    let mut second = notifications
        .subscribe(&[Channel::Contracts])
        .await
        .unwrap();

    publish(
        &redis,
        "test:contracts",
        r#"{"event":"ContractsChanged","seq":"4"}"#,
    )
    .await;

    let changed = Event::ContractsChanged { seq: Seq::from(4) };
    assert_eq!(next_event(&mut first).await, changed);
    assert_eq!(next_event(&mut second).await, changed);
}

#[tokio::test]
async fn a_message_that_is_no_event_is_dropped() {
    let redis = TestRedis::start().await;
    let notifications = open(&redis, "test:").await;
    let mut events = notifications
        .subscribe(&[Channel::Contracts])
        .await
        .unwrap();

    publish(&redis, "test:contracts", "garbage").await;
    publish(
        &redis,
        "test:contracts",
        r#"{"event":"ContractsChanged","seq":"5"}"#,
    )
    .await;

    assert_eq!(
        next_event(&mut events).await,
        Event::ContractsChanged { seq: Seq::from(5) }
    );
}

#[tokio::test]
async fn a_dropped_subscription_no_longer_receives_events() {
    let redis = TestRedis::start().await;
    let notifications = open(&redis, "test:").await;
    let dropped = notifications
        .subscribe(&[Channel::Contracts])
        .await
        .unwrap();
    let mut kept = notifications
        .subscribe(&[Channel::Contracts])
        .await
        .unwrap();
    drop(dropped);

    publish(
        &redis,
        "test:contracts",
        r#"{"event":"ContractsChanged","seq":"6"}"#,
    )
    .await;

    assert_eq!(
        next_event(&mut kept).await,
        Event::ContractsChanged { seq: Seq::from(6) }
    );
    assert_eq!(notifications.hub.subscriptions().all.len(), 1);
}

#[tokio::test]
async fn a_subscriber_that_falls_behind_loses_the_oldest_events() {
    let redis = TestRedis::start().await;
    let notifications = open(&redis, "test:").await;
    let mut events = notifications
        .subscribe(&[Channel::Contracts])
        .await
        .unwrap();
    let overflow = u64::try_from(INBOX_CAPACITY).unwrap() + 2;

    for seq in 1..=overflow {
        publish(
            &redis,
            "test:contracts",
            &format!(r#"{{"event":"ContractsChanged","seq":"{seq}"}}"#),
        )
        .await;
    }
    let newest = Event::ContractsChanged {
        seq: Seq::from(overflow),
    };
    tokio::time::timeout(WAIT, async {
        while newest_delivered(&notifications).as_ref() != Some(&newest) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("every published event reaches the inbox");
    let mut kept = Vec::new();
    while kept.len() < INBOX_CAPACITY {
        kept.push(next_event(&mut events).await);
    }

    assert_eq!(
        kept.first(),
        Some(&Event::ContractsChanged { seq: Seq::from(3) })
    );
    assert_eq!(
        kept.last(),
        Some(&Event::ContractsChanged {
            seq: Seq::from(overflow)
        })
    );
}

#[test]
fn a_message_that_is_no_event_is_dropped_with_a_warning_naming_its_channel() {
    let hub = Hub::default();
    let log = CapturedLog::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .without_time()
        .with_writer(move || writer.clone())
        .finish();
    let _default = crate::test_support::set_logger(subscriber);

    hub.receive(PushInfo {
        kind: redis::PushKind::Message,
        data: vec![
            redis::Value::BulkString(b"test:contracts".to_vec()),
            redis::Value::BulkString(b"garbage".to_vec()),
        ],
    });

    assert_eq!(
        log.text(),
        " WARN ostrel_backend_redis::notifications: dropped a notification the Redis backend cannot read \
         channel=\"test:contracts\" error=the payload is not a JSON object of text fields\n"
    );
}

#[test]
fn a_push_that_is_not_a_published_message_is_ignored() {
    let hub = Hub::default();
    let subscription = Subscription::new(vec!["test:contracts".to_owned()]);
    hub.add(&subscription);

    hub.receive(PushInfo {
        kind: redis::PushKind::Subscribe,
        data: vec![
            redis::Value::BulkString(b"test:contracts".to_vec()),
            redis::Value::Int(1),
        ],
    });

    assert_eq!(subscription.inbox.queued(), []);
}

#[tokio::test]
async fn a_subscription_without_channels_is_invalid() {
    let redis = TestRedis::start().await;
    let notifications = open(&redis, "test:").await;

    let error = notifications.subscribe(&[]).await.err().unwrap();

    let BackendError::Invalid { detail } = &error else {
        panic!("expected an invalid request, got {error:?}");
    };
    assert_eq!(detail, "a subscription needs at least one channel");
}

fn call_id() -> ostrel_gateway_proto::identifiers::CallId {
    "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f".parse().unwrap()
}

fn keys() -> Keys {
    Keys::new(KeyPrefix::new("test:").unwrap())
}

#[test]
fn reads_stream_activity_of_either_direction() {
    let call_id = call_id();
    let cases = [("up", StreamDirection::Up), ("down", StreamDirection::Down)];

    for (name, direction) in cases {
        let payload =
            format!(r#"{{"event":"StreamActivity","call_id":"{call_id}","direction":"{name}"}}"#);

        assert_eq!(
            decode_event(payload.as_bytes()),
            Ok(Event::StreamActivity {
                stream: StreamRef { call_id, direction },
            })
        );
    }
    assert_eq!(
        decode_event(
            format!(r#"{{"event":"StreamActivity","call_id":"{call_id}","direction":"sideways"}}"#)
                .as_bytes()
        ),
        Err(EventPayloadError::InvalidField {
            field: "direction",
            value: "sideways".to_owned(),
        })
    );
}

#[test]
fn every_event_is_published_as_the_scripts_publish_it() {
    let call_id = call_id();
    let events = [
        Event::ContractsChanged {
            seq: Seq::from(u64::MAX),
        },
        Event::MembershipChanged { op: create() },
        Event::Enqueued {
            op: create(),
            group: QueueGroup::Group("default".parse().unwrap()),
        },
        Event::Enqueued {
            op: create(),
            group: QueueGroup::Unassigned,
        },
        Event::CallChanged {
            call_id,
            state: CallState::Backoff,
        },
        Event::CancelAttempt {
            attempt: AttemptRef {
                call_id,
                branch: "blue".parse().unwrap(),
                attempt: AttemptNumber::try_from(3).unwrap(),
            },
            reason: "caller \"gave\" up\n".to_owned(),
        },
        Event::StreamActivity {
            stream: StreamRef {
                call_id,
                direction: StreamDirection::Down,
            },
        },
    ];

    for event in events {
        assert_eq!(
            decode_event(&encode_event(&event).unwrap()),
            Ok(event.clone())
        );
    }
    assert_eq!(
        encode_event(&Event::CallChanged {
            call_id,
            state: CallState::Completed,
        }),
        Some(
            format!(r#"{{"call_id":"{call_id}","event":"CallChanged","state":"COMPLETED"}}"#)
                .into_bytes()
        )
    );
}

#[test]
fn a_notification_is_published_on_the_redis_channel_of_its_channel() {
    let call_id = call_id();
    let event = Event::CallChanged {
        call_id,
        state: CallState::Running,
    };

    assert_eq!(
        published(&keys(), &Channel::Call(call_id), &event),
        Ok(Published {
            channel: format!("test:call:{call_id}"),
            payload: encode_event(&event).unwrap(),
        })
    );
}

#[test]
fn a_notification_its_channel_does_not_carry_is_invalid() {
    let call_id = call_id();
    let event = Event::CallChanged {
        call_id,
        state: CallState::Running,
    };

    let error = published(&keys(), &Channel::Contracts, &event).unwrap_err();

    assert_eq!(
        error,
        NotifyError::NotCarried {
            channel: Channel::Contracts,
            event: Box::new(event.clone()),
        }
    );
    let BackendError::Invalid { detail } = BackendError::from(error) else {
        panic!("a notification its channel does not carry is an invalid request");
    };
    assert_eq!(
        detail,
        format!("channel contracts does not carry {event:?}")
    );
}

#[test]
fn the_hub_knows_every_channel_an_open_subscription_holds() {
    let hub = Hub::default();
    let first = Subscription::new(vec!["test:contracts".to_owned(), "test:a".to_owned()]);
    let second = Subscription::new(vec!["test:contracts".to_owned(), "test:b".to_owned()]);
    let dropped = Subscription::new(vec!["test:c".to_owned()]);
    hub.add(&first);
    hub.add(&second);
    hub.add(&dropped);
    drop(dropped);

    assert_eq!(
        hub.channels(),
        BTreeSet::from([
            "test:a".to_owned(),
            "test:b".to_owned(),
            "test:contracts".to_owned()
        ])
    );
}

#[test]
fn removing_channels_stops_delivering_them_to_every_subscription_which_keep_the_others() {
    let hub = Hub::default();
    let first = Subscription::new(vec!["test:contracts".to_owned(), "test:a".to_owned()]);
    let second = Subscription::new(vec!["test:contracts".to_owned()]);
    hub.add(&first);
    hub.add(&second);
    let changed = Event::ContractsChanged { seq: Seq::from(1) };
    hub.publish("test:contracts", &changed);

    hub.remove_channels(&["test:contracts".to_owned()]);
    hub.publish(
        "test:contracts",
        &Event::ContractsChanged { seq: Seq::from(2) },
    );
    hub.publish("test:a", &Event::ContractsChanged { seq: Seq::from(3) });

    assert_eq!(
        first.inbox.queued(),
        [
            changed.clone(),
            Event::ContractsChanged { seq: Seq::from(3) }
        ]
    );
    assert_eq!(second.inbox.queued(), [changed]);
    assert_eq!(hub.channels(), BTreeSet::from(["test:a".to_owned()]));
}

#[test]
fn a_disconnection_is_no_published_message() {
    let hub = Hub::default();
    let subscription = Subscription::new(vec!["test:contracts".to_owned()]);
    hub.add(&subscription);

    hub.receive(PushInfo {
        kind: redis::PushKind::Disconnection,
        data: Vec::new(),
    });

    assert_eq!(subscription.inbox.queued(), []);
}

#[test]
fn each_channel_has_one_pub_sub_connection_of_the_configured_number() {
    let one = NonZeroU32::new(1).unwrap();
    let four = NonZeroU32::new(4).unwrap();
    let names: Vec<String> = (0..64).map(|n| format!("test:call:{n}")).collect();

    let spread: BTreeSet<usize> = names.iter().map(|name| connection_of(name, four)).collect();

    assert_eq!(spread, BTreeSet::from([0, 1, 2, 3]));
    for name in &names {
        assert_eq!(connection_of(name, one), 0);
        assert_eq!(connection_of(name, four), connection_of(name, four));
    }
}

async fn subscriber_counts(redis: &TestRedis, channels: &[&str]) -> Vec<(String, i64)> {
    let mut command = redis::cmd("PUBSUB");
    command.arg("NUMSUB");
    for channel in channels {
        command.arg(*channel);
    }
    command.query_async(&mut redis.admin().await).await.unwrap()
}

async fn pub_sub_clients(redis: &TestRedis) -> usize {
    let list: String = redis::cmd("CLIENT")
        .arg("LIST")
        .arg("TYPE")
        .arg("pubsub")
        .query_async(&mut redis.admin().await)
        .await
        .unwrap();
    list.lines().count()
}

#[tokio::test]
async fn unsubscribing_stops_redis_delivering_the_channel_and_keeps_the_others() {
    let redis = TestRedis::start().await;
    let notifications = open(&redis, "test:").await;
    let mut events = notifications
        .subscribe(&[Channel::Contracts, Channel::Membership])
        .await
        .unwrap();

    notifications
        .unsubscribe(&[Channel::Contracts])
        .await
        .unwrap();

    assert_eq!(
        subscriber_counts(&redis, &["test:contracts", "test:membership"]).await,
        [
            ("test:contracts".to_owned(), 0),
            ("test:membership".to_owned(), 1)
        ]
    );
    publish(
        &redis,
        "test:contracts",
        r#"{"event":"ContractsChanged","seq":"1"}"#,
    )
    .await;
    publish(
        &redis,
        "test:membership",
        r#"{"event":"MembershipChanged","op":"acme.orders.v1.Orders/Create"}"#,
    )
    .await;
    assert_eq!(
        next_event(&mut events).await,
        Event::MembershipChanged { op: create() }
    );
}

#[tokio::test]
async fn a_channel_subscribed_again_after_an_unsubscribe_is_delivered_again() {
    let redis = TestRedis::start().await;
    let notifications = open(&redis, "test:").await;
    let _unsubscribed = notifications
        .subscribe(&[Channel::Contracts])
        .await
        .unwrap();
    notifications
        .unsubscribe(&[Channel::Contracts])
        .await
        .unwrap();

    let mut events = notifications
        .subscribe(&[Channel::Contracts])
        .await
        .unwrap();
    publish(
        &redis,
        "test:contracts",
        r#"{"event":"ContractsChanged","seq":"4"}"#,
    )
    .await;

    assert_eq!(
        next_event(&mut events).await,
        Event::ContractsChanged { seq: Seq::from(4) }
    );
}

#[tokio::test]
async fn unsubscribing_from_no_channel_is_invalid() {
    let redis = TestRedis::start().await;
    let notifications = open(&redis, "test:").await;

    let error = notifications.unsubscribe(&[]).await.unwrap_err();

    let BackendError::Invalid { detail } = &error else {
        panic!("expected an invalid request, got {error:?}");
    };
    assert_eq!(detail, "an unsubscribe needs at least one channel");
}

/// Sixteen calls whose channels the two pub/sub connections of a node with two share.
fn calls_on_two_connections() -> Vec<ostrel_gateway_proto::identifiers::CallId> {
    let calls: Vec<ostrel_gateway_proto::identifiers::CallId> = (0..16)
        .map(|n| {
            format!("c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e{n:02x}")
                .parse()
                .unwrap()
        })
        .collect();
    let two = NonZeroU32::new(2).unwrap();
    assert_eq!(
        calls
            .iter()
            .map(|call_id| connection_of(&format!("test:call:{call_id}"), two))
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([0, 1]),
        "the calls' channels are spread over both connections"
    );
    calls
}

fn queued(call_id: ostrel_gateway_proto::identifiers::CallId) -> Event {
    Event::CallChanged {
        call_id,
        state: CallState::Queued,
    }
}

#[tokio::test]
async fn channels_are_spread_over_the_configured_pub_sub_connections() {
    let redis = TestRedis::start().await;
    let notifications = open_over(&redis, "test:", 2).await;
    let calls = calls_on_two_connections();
    let channels: Vec<Channel> = calls.iter().copied().map(Channel::Call).collect();
    let mut events = notifications.subscribe(&channels).await.unwrap();

    assert_eq!(pub_sub_clients(&redis).await, 2);
    for call_id in &calls {
        publish(
            &redis,
            &format!("test:call:{call_id}"),
            &String::from_utf8(encode_event(&queued(*call_id)).unwrap()).unwrap(),
        )
        .await;
    }
    let mut received = Vec::new();
    while received.len() < calls.len() {
        received.push(next_event(&mut events).await);
    }
    for call_id in &calls {
        assert_eq!(
            received
                .iter()
                .filter(|event| **event == queued(*call_id))
                .count(),
            1,
            "the event of {call_id} arrives exactly once, among {received:?}"
        );
    }
}

#[tokio::test]
async fn a_subscription_of_channels_one_connection_owns_subscribes_on_that_connection_only() {
    let redis = TestRedis::start().await;
    let notifications = open_over(&redis, "test:", 2).await;
    let call_id = calls_on_two_connections()[0];

    let mut events = notifications
        .subscribe(&[Channel::Call(call_id)])
        .await
        .unwrap();

    assert_eq!(pub_sub_clients(&redis).await, 1);
    publish(
        &redis,
        &format!("test:call:{call_id}"),
        &String::from_utf8(encode_event(&queued(call_id)).unwrap()).unwrap(),
    )
    .await;
    assert_eq!(next_event(&mut events).await, queued(call_id));
}

/// Publishes `event` on `channel` until `events` receives it: a reopened pub/sub connection subscribes again
/// some time after the old one dropped, and what is published before is lost.
async fn await_delivery_resumed(
    redis: &TestRedis,
    events: &mut EventStream,
    channel: &str,
    event: &Event,
) {
    let payload = String::from_utf8(encode_event(event).unwrap()).unwrap();
    tokio::time::timeout(WAIT, async {
        loop {
            publish(redis, channel, &payload).await;
            let next = poll_fn(|cx| events.as_mut().poll_next(cx));
            if let Ok(Some(received)) = tokio::time::timeout(Duration::from_millis(50), next).await
                && received == *event
            {
                return;
            }
        }
    })
    .await
    .expect("delivery resumes on a reopened pub/sub connection");
}

async fn kill_pub_sub_clients(redis: &TestRedis) -> i64 {
    redis::cmd("CLIENT")
        .arg("KILL")
        .arg("TYPE")
        .arg("pubsub")
        .query_async(&mut redis.admin().await)
        .await
        .unwrap()
}

#[tokio::test]
async fn dropped_pub_sub_connections_are_reopened_and_subscribe_every_channel_again() {
    let redis = TestRedis::start().await;
    let notifications = open_over(&redis, "test:", 2).await;
    let calls = calls_on_two_connections();
    let mut channels: Vec<Channel> = calls.iter().copied().map(Channel::Call).collect();
    channels.push(Channel::Membership);
    let mut events = notifications.subscribe(&channels).await.unwrap();
    notifications
        .unsubscribe(&[Channel::Membership])
        .await
        .unwrap();

    assert_eq!(kill_pub_sub_clients(&redis).await, 2);

    for call_id in &calls {
        await_delivery_resumed(
            &redis,
            &mut events,
            &format!("test:call:{call_id}"),
            &queued(*call_id),
        )
        .await;
    }
    assert_eq!(pub_sub_clients(&redis).await, 2);
    assert_eq!(
        subscriber_counts(&redis, &["test:membership"]).await,
        [("test:membership".to_owned(), 0)],
        "a channel unsubscribed from is not subscribed again"
    );
}

/// How many `PING`s the server has run since its statistics were reset.
async fn pings_run(redis: &TestRedis) -> u64 {
    let stats: String = redis::cmd("INFO")
        .arg("commandstats")
        .query_async(&mut redis.admin().await)
        .await
        .unwrap();
    stats
        .lines()
        .find_map(|line| line.strip_prefix("cmdstat_ping:calls="))
        .and_then(|rest| rest.split(',').next())
        .map_or(0, |calls| calls.parse().unwrap())
}

/// Waits, in real time, until the server has run `pings` `PING`s: the connection's own, since nothing else pings.
async fn until_pings_run(redis: &TestRedis, pings: u64) {
    tokio::time::timeout(Duration::from_secs(60), async {
        while pings_run(redis).await < pings {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the pub/sub connection pings the server");
}

/// A connection that answers is never found silent by its `PING`s, whatever the number of intervals it has lived:
/// the `PING` is valid on a subscribed connection and its reply is read as what it is. The pool's command timeout is
/// one no delay reaches and only the interval between the `PING`s is short, so that the reply of a healthy server
/// is never given up on; the wait is for the server to have counted the `PING`s, not for a time.
#[tokio::test]
async fn a_healthy_pub_sub_connection_is_not_found_silent_by_its_pings_and_keeps_delivering() {
    let redis = TestRedis::start().await;
    redis::cmd("CONFIG")
        .arg("RESETSTAT")
        .query_async::<()>(&mut redis.admin().await)
        .await
        .unwrap();
    let notifications = open(&redis, "test:").await;
    let mut events = notifications
        .subscribe(&[Channel::Contracts])
        .await
        .unwrap();
    let connection = Arc::clone(&notifications.connections[0]);
    let mut silent = std::pin::pin!(connection.until_silent(Duration::from_millis(20)));

    tokio::select! {
        biased;
        () = &mut silent => panic!("a PING of a healthy subscribed connection failed"),
        () = until_pings_run(&redis, 4) => {}
    }

    publish(
        &redis,
        "test:contracts",
        r#"{"event":"ContractsChanged","seq":"1"}"#,
    )
    .await;
    assert_eq!(
        next_event(&mut events).await,
        Event::ContractsChanged { seq: Seq::from(1) }
    );
}

/// The peer goes silent without closing the connection, which no push announces, and the address then moves to
/// another Redis: the connection must notice and subscribe again on the new one.
#[tokio::test]
async fn a_pub_sub_connection_whose_peer_went_silent_is_reopened_on_the_moved_address() {
    let (old, new) = (TestRedis::start().await, TestRedis::start().await);
    let relay = MutableRelay::to(&old);
    let notifications = open_timing_out_after(
        &format!("redis://{}", relay.address),
        "test:",
        1,
        Duration::from_millis(300),
    )
    .await;
    let mut events = notifications
        .subscribe(&[Channel::Contracts])
        .await
        .unwrap();
    relay.mute();
    relay.point_at(&new);

    await_delivery_resumed(
        &new,
        &mut events,
        "test:contracts",
        &Event::ContractsChanged { seq: Seq::from(1) },
    )
    .await;
}

#[tokio::test]
async fn a_pub_sub_connection_dropped_twice_is_reopened_each_time() {
    let redis = TestRedis::start().await;
    let notifications = open(&redis, "test:").await;
    let mut events = notifications
        .subscribe(&[Channel::Contracts])
        .await
        .unwrap();

    for seq in [1, 2] {
        assert_eq!(kill_pub_sub_clients(&redis).await, 1);
        await_delivery_resumed(
            &redis,
            &mut events,
            "test:contracts",
            &Event::ContractsChanged {
                seq: Seq::from(seq),
            },
        )
        .await;
    }
}

fn has_drop_signal(connection: &PubSubConnection) -> bool {
    let signalled = std::pin::pin!(connection.dropped.notified());
    signalled
        .poll(&mut Context::from_waker(Waker::noop()))
        .is_ready()
}

#[test]
fn a_push_is_a_message_for_the_hub_or_the_drop_of_the_current_connection() {
    let hub = Hub::default();
    let subscription = Subscription::new(vec!["test:contracts".to_owned()]);
    hub.add(&subscription);
    let connection = PubSubConnection::new(0, NonZeroU32::MIN);
    connection.generation.store(2, Ordering::SeqCst);
    let watched = Arc::downgrade(&connection);
    let disconnection = || PushInfo {
        kind: redis::PushKind::Disconnection,
        data: Vec::new(),
    };

    on_push(
        PushInfo {
            kind: redis::PushKind::Message,
            data: vec![
                redis::Value::BulkString(b"test:contracts".to_vec()),
                redis::Value::BulkString(br#"{"event":"ContractsChanged","seq":"1"}"#.to_vec()),
            ],
        },
        &hub,
        &watched,
        2,
    );
    assert_eq!(
        subscription.inbox.queued(),
        [Event::ContractsChanged { seq: Seq::from(1) }]
    );
    assert!(!has_drop_signal(&connection), "a message is no drop");

    on_push(disconnection(), &hub, &watched, 1);
    assert!(
        !has_drop_signal(&connection),
        "the drop of a connection already replaced is ignored"
    );

    on_push(disconnection(), &hub, &watched, 2);
    assert!(
        has_drop_signal(&connection),
        "the drop of the current connection is signalled"
    );

    drop(connection);
    on_push(disconnection(), &hub, &watched, 2);
}

#[tokio::test]
async fn a_subscription_redis_refuses_fails_with_its_error_and_receives_nothing() {
    let redis = TestRedis::start().await;
    redis
        .add_user("limited", "secret", &["~*", "&test:membership", "+@all"])
        .await;
    let notifications = open_at(&redis.url_for("limited", "secret"), "test:", 1).await;

    let error = notifications
        .subscribe(&[Channel::Contracts])
        .await
        .err()
        .unwrap();

    let BackendError::Internal { source } = &error else {
        panic!("expected an internal error, got {error:?}");
    };
    assert_eq!(
        source.downcast_ref::<redis::RedisError>().unwrap().kind(),
        redis::ErrorKind::Server(redis::ServerErrorKind::NoPerm)
    );
    assert_eq!(notifications.hub.channels(), BTreeSet::new());
}

#[tokio::test]
async fn a_pub_sub_connection_that_cannot_be_reopened_is_tried_again_until_it_opens() {
    let redis = TestRedis::start().await;
    redis
        .add_user("node", "secret", &["~*", "&*", "+@all"])
        .await;
    let log = CapturedLog::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .without_time()
        .with_writer(move || writer.clone())
        .finish();
    let _default = crate::test_support::set_logger(subscriber);
    let notifications = open_at(&redis.url_for("node", "secret"), "test:", 1).await;
    let mut events = notifications
        .subscribe(&[Channel::Contracts])
        .await
        .unwrap();
    let cannot_reopen = " WARN ostrel_backend_redis::notifications: cannot reopen the Redis pub/sub connection connection=0 error=";

    redis::cmd("ACL")
        .arg("SETUSER")
        .arg("node")
        .arg("off")
        .query_async::<()>(&mut redis.admin().await)
        .await
        .unwrap();
    kill_pub_sub_clients(&redis).await;
    tokio::time::timeout(WAIT, async {
        while !log.text().contains(cannot_reopen) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("reopening fails while the user is off");
    redis::cmd("ACL")
        .arg("SETUSER")
        .arg("node")
        .arg("on")
        .query_async::<()>(&mut redis.admin().await)
        .await
        .unwrap();

    await_delivery_resumed(
        &redis,
        &mut events,
        "test:contracts",
        &Event::ContractsChanged { seq: Seq::from(3) },
    )
    .await;
    let text = log.text();
    let lines: Vec<&str> = text
        .lines()
        .filter(|line| line.contains("ostrel_backend_redis::notifications"))
        .collect();
    assert_eq!(
        lines.first(),
        Some(
            &" WARN ostrel_backend_redis::notifications: the Redis pub/sub connection dropped; reopening it connection=0"
        )
    );
    let retries = &lines[1..lines.len() - 1];
    assert!(!retries.is_empty(), "{lines:?}");
    assert!(
        retries
            .iter()
            .all(|line| line.starts_with(cannot_reopen) && line.contains(" retry_in=")),
        "{lines:?}"
    );
    assert_eq!(
        lines.last(),
        Some(
            &" INFO ostrel_backend_redis::notifications: reopened the Redis pub/sub connection connection=0"
        )
    );
}

/// The Redis channels under `test:` the pub/sub connections are subscribed to, as Redis itself lists them.
async fn subscribed_channels(redis: &TestRedis) -> BTreeSet<String> {
    redis::cmd("PUBSUB")
        .arg("CHANNELS")
        .arg("test:*")
        .query_async::<BTreeSet<String>>(&mut redis.admin().await)
        .await
        .unwrap()
}

async fn until_subscribed_to(redis: &TestRedis, expected: &[&str]) {
    let expected: BTreeSet<String> = expected.iter().map(|name| (*name).to_owned()).collect();
    tokio::time::timeout(WAIT, async {
        while subscribed_channels(redis).await != expected {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_elapsed| panic!("Redis never listed exactly {expected:?}"));
}

#[tokio::test]
async fn a_dropped_last_subscription_of_a_channel_unsubscribes_it_on_redis() {
    let redis = TestRedis::start().await;
    let notifications = open(&redis, "test:").await;
    let events = notifications
        .subscribe(&[Channel::Contracts, Channel::Membership])
        .await
        .unwrap();
    until_subscribed_to(&redis, &["test:contracts", "test:membership"]).await;

    drop(events);

    until_subscribed_to(&redis, &[]).await;
}

#[tokio::test]
async fn a_dropped_subscription_leaves_a_channel_another_one_holds_subscribed() {
    let redis = TestRedis::start().await;
    let notifications = open(&redis, "test:").await;
    let first = notifications
        .subscribe(&[Channel::Contracts])
        .await
        .unwrap();
    let mut second = notifications
        .subscribe(&[Channel::Contracts, Channel::Membership])
        .await
        .unwrap();
    until_subscribed_to(&redis, &["test:contracts", "test:membership"]).await;

    drop(first);
    let marker = notifications
        .subscribe(&[Channel::Call(call_id())])
        .await
        .unwrap();
    drop(marker);
    until_subscribed_to(&redis, &["test:contracts", "test:membership"]).await;
    publish(
        &redis,
        "test:contracts",
        r#"{"event":"ContractsChanged","seq":"9"}"#,
    )
    .await;

    assert_eq!(
        next_event(&mut second).await,
        Event::ContractsChanged { seq: Seq::from(9) }
    );
}

/// Two calls whose channels the two connections own, one each.
fn a_call_of_each_connection() -> (
    ostrel_gateway_proto::identifiers::CallId,
    ostrel_gateway_proto::identifiers::CallId,
) {
    let two = NonZeroU32::new(2).unwrap();
    let calls = calls_on_two_connections();
    let owned_by = |index| {
        *calls
            .iter()
            .find(|call_id| connection_of(&format!("test:call:{call_id}"), two) == index)
            .unwrap()
    };
    (owned_by(0), owned_by(1))
}

fn connection_of_call(call_id: ostrel_gateway_proto::identifiers::CallId) -> usize {
    connection_of(&format!("test:call:{call_id}"), NonZeroU32::new(2).unwrap())
}

/// Polls `future` once and gives it back, so a test can ask what it has done up to its first wait.
async fn poll_once<F: Future + Unpin>(future: &mut F) -> bool {
    poll_fn(|cx| Poll::Ready(Pin::new(&mut *future).poll(cx).is_ready())).await
}

#[tokio::test]
async fn a_subscribe_takes_the_turn_of_the_connections_that_own_its_channels_and_no_other() {
    let redis = TestRedis::start().await;
    let notifications = open_over(&redis, "test:", 2).await;
    let (on_first, on_second) = a_call_of_each_connection();
    let outside = notifications
        .changes
        .of_connection(connection_of_call(on_first))
        .await;

    let first_channel = [Channel::Call(on_first)];
    let mut waiting = Box::pin(notifications.subscribe(&first_channel));
    let finished = poll_once(&mut waiting).await;

    assert!(!finished);
    assert_eq!(
        notifications.hub.subscriptions().all.len(),
        0,
        "it waits for the turn before it enters the hub"
    );
    let other = tokio::time::timeout(WAIT, notifications.subscribe(&[Channel::Call(on_second)]))
        .await
        .expect("a subscribe of a channel of the other connection does not wait for the held turn")
        .unwrap();
    assert_eq!(notifications.hub.subscriptions().all.len(), 1);
    drop(outside);
    let held = tokio::time::timeout(WAIT, waiting)
        .await
        .expect("the subscribe has its turn once the held one is given back")
        .unwrap();
    assert_eq!(notifications.hub.subscriptions().all.len(), 2);
    drop((held, other));
}

#[tokio::test]
async fn an_unsubscribe_takes_the_turn_of_the_connections_that_own_its_channels_and_no_other() {
    let redis = TestRedis::start().await;
    let notifications = open_over(&redis, "test:", 2).await;
    let (on_first, on_second) = a_call_of_each_connection();
    let _events = notifications
        .subscribe(&[Channel::Call(on_first), Channel::Call(on_second)])
        .await
        .unwrap();
    let outside = notifications
        .changes
        .of_connection(connection_of_call(on_first))
        .await;
    let name_of = |call_id| format!("test:call:{call_id}");

    let first_channel = [Channel::Call(on_first)];
    let mut waiting = Box::pin(notifications.unsubscribe(&first_channel));
    let finished = poll_once(&mut waiting).await;

    assert!(!finished);
    assert!(
        notifications.hub.channels().contains(&name_of(on_first)),
        "it waits for the turn before it leaves the hub"
    );
    tokio::time::timeout(WAIT, notifications.unsubscribe(&[Channel::Call(on_second)]))
        .await
        .expect(
            "an unsubscribe of a channel of the other connection does not wait for the held turn",
        )
        .unwrap();
    assert!(!notifications.hub.channels().contains(&name_of(on_second)));
    drop(outside);
    tokio::time::timeout(WAIT, waiting)
        .await
        .expect("the unsubscribe has its turn once the held one is given back")
        .unwrap();
    assert!(!notifications.hub.channels().contains(&name_of(on_first)));
}

#[tokio::test]
async fn the_close_of_a_dropped_subscription_decides_which_channels_nobody_holds_under_the_turns_of_their_connections()
 {
    let redis = TestRedis::start().await;
    let notifications = open_over(&redis, "test:", 2).await;
    let (call_id, _other) = a_call_of_each_connection();
    let name = format!("test:call:{call_id}");
    let dropped = notifications
        .subscribe(&[Channel::Call(call_id)])
        .await
        .unwrap();
    let outside = notifications
        .changes
        .of_connection(connection_of_call(call_id))
        .await;

    drop(dropped);
    tokio::task::yield_now().await;
    let arrived = Subscription::new(vec![name.clone()]);
    notifications.hub.add(&arrived);
    drop(outside);

    tokio::time::timeout(WAIT, async {
        loop {
            let _turn = notifications
                .changes
                .of_connection(connection_of_call(call_id))
                .await;
            if notifications.hub.channels().contains(&name) {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the subscription that arrived while the closer waited holds the channel");
    let closed = subscriber_counts(&redis, &[name.as_str()]).await;
    assert_eq!(
        closed,
        [(name, 1)],
        "the closer saw the channel held by the subscription that arrived while it waited for the turn, so it did not unsubscribe it"
    );
}

fn next_ready(events: &mut EventStream) -> Poll<Option<Event>> {
    events
        .as_mut()
        .poll_next(&mut Context::from_waker(Waker::noop()))
}

fn stream_of(subscription: &Arc<Subscription>) -> EventStream {
    let (closing, _closed) = mpsc::unbounded_channel();
    Box::pin(Subscriber {
        subscription: Arc::clone(subscription),
        hub: Arc::default(),
        closing,
    })
}

#[test]
fn a_subscription_that_lost_events_to_a_full_inbox_is_told_so_after_the_ones_it_kept() {
    let subscription = Subscription::new(vec!["test:contracts".to_owned()]);
    let mut events = stream_of(&subscription);
    let kept = u64::try_from(INBOX_CAPACITY).unwrap();

    for seq in 1..=kept + 1 {
        subscription.deliver(&Event::ContractsChanged {
            seq: Seq::from(seq),
        });
    }

    for seq in 2..=kept + 1 {
        assert_eq!(
            next_ready(&mut events),
            Poll::Ready(Some(Event::ContractsChanged {
                seq: Seq::from(seq)
            }))
        );
    }
    assert_eq!(
        next_ready(&mut events),
        Poll::Ready(Some(Event::Delivery(Delivery::Resumed)))
    );
    assert_eq!(next_ready(&mut events), Poll::Pending, "told once");
}

#[test]
fn a_subscription_that_lost_nothing_is_told_nothing() {
    let subscription = Subscription::new(vec!["test:contracts".to_owned()]);
    let mut events = stream_of(&subscription);
    let kept = u64::try_from(INBOX_CAPACITY).unwrap();

    for seq in 1..=kept {
        subscription.deliver(&Event::ContractsChanged {
            seq: Seq::from(seq),
        });
    }

    for _ in 0..kept {
        assert!(matches!(
            next_ready(&mut events),
            Poll::Ready(Some(Event::ContractsChanged { .. }))
        ));
    }
    assert_eq!(next_ready(&mut events), Poll::Pending);
}

#[test]
fn a_notice_of_delivery_goes_only_to_the_subscriptions_holding_a_channel_of_the_connection() {
    let two = NonZeroU32::new(2).unwrap();
    let on = |index: usize| {
        (0..10_000)
            .map(|n| format!("test:call:{n}"))
            .find(|name| connection_of(name, two) == index)
            .unwrap()
    };
    let hub = Hub::default();
    let first = Subscription::new(vec![on(0)]);
    let second = Subscription::new(vec![on(1)]);
    let both = Subscription::new(vec![on(0), on(1)]);
    for subscription in [&first, &second, &both] {
        hub.add(subscription);
    }
    let (mut first_events, mut second_events, mut both_events) =
        (stream_of(&first), stream_of(&second), stream_of(&both));

    hub.tell(&PubSubConnection::new(0, two), Delivery::Interrupted);

    let interrupted = Poll::Ready(Some(Event::Delivery(Delivery::Interrupted)));
    assert_eq!(next_ready(&mut first_events), interrupted);
    assert_eq!(next_ready(&mut both_events), interrupted);
    assert_eq!(next_ready(&mut second_events), Poll::Pending);
}

#[tokio::test]
async fn a_subscription_is_told_when_its_pub_sub_connection_dropped_and_resumed_only_once_it_is_subscribed_again()
 {
    let redis = TestRedis::start().await;
    let relay = MutableRelay::to(&redis);
    let notifications = open_at(&format!("redis://{}", relay.address), "test:", 1).await;
    let mut events = notifications
        .subscribe(&[Channel::Contracts])
        .await
        .unwrap();
    let held = relay.hold_subscribes();

    assert_eq!(kill_pub_sub_clients(&redis).await, 1);

    assert_eq!(
        next_event(&mut events).await,
        Event::Delivery(Delivery::Interrupted)
    );
    tokio::task::spawn_blocking(move || held.recv_timeout(WAIT))
        .await
        .unwrap()
        .expect("the reopened connection sends its SUBSCRIBE");
    assert_eq!(
        next_ready(&mut events),
        Poll::Pending,
        "a subscription is not told delivery is back while its channels are not subscribed"
    );
    relay.release_subscribes();
    assert_eq!(
        next_event(&mut events).await,
        Event::Delivery(Delivery::Resumed)
    );
    publish(&redis, "test:contracts", &encoded(&contracts_changed(1))).await;
    assert_eq!(next_event(&mut events).await, contracts_changed(1));
}

fn contracts_changed(seq: u64) -> Event {
    Event::ContractsChanged {
        seq: Seq::from(seq),
    }
}

fn encoded(event: &Event) -> String {
    String::from_utf8(encode_event(event).unwrap()).unwrap()
}

#[tokio::test]
async fn a_subscription_made_while_its_pub_sub_connection_is_down_starts_interrupted_and_is_resumed_and_delivered_by_the_reopening()
 {
    let redis = TestRedis::start().await;
    let notifications = open(&redis, "test:").await;
    notifications.connections[0].replace(None);

    let mut events = notifications
        .subscribe(&[Channel::Contracts])
        .await
        .unwrap();

    assert_eq!(
        next_event(&mut events).await,
        Event::Delivery(Delivery::Interrupted),
        "the subscription starts interrupted"
    );
    notifications.connections[0].dropped.notify_one();
    assert_eq!(
        next_event(&mut events).await,
        Event::Delivery(Delivery::Interrupted),
        "the drop the connection is reopened for is told as every drop is"
    );
    assert_eq!(
        next_event(&mut events).await,
        Event::Delivery(Delivery::Resumed),
        "the reopening tells the subscription it holds a channel of the connection"
    );
    publish(&redis, "test:contracts", &encoded(&contracts_changed(1))).await;
    assert_eq!(
        next_event(&mut events).await,
        contracts_changed(1),
        "the reopening subscribed the channel the subscription was made for"
    );
}

#[test]
fn a_message_is_handed_only_to_the_subscriptions_that_hold_its_channel_however_many_are_open() {
    let hub = Hub::default();
    let held: Vec<Arc<Subscription>> = (0..1_000)
        .map(|n| Subscription::new(vec![format!("test:call:{n}")]))
        .collect();
    for subscription in &held {
        hub.add(subscription);
    }
    let changed = Event::ContractsChanged { seq: Seq::from(1) };

    hub.publish("test:call:7", &changed);

    assert_eq!(
        (
            hub.examined.load(Ordering::SeqCst),
            held[7].inbox.queued().len(),
            held[8].inbox.queued().len()
        ),
        (1, 1, 0)
    );
}

#[test]
fn dropping_the_stream_of_a_subscription_forgets_it_and_the_channels_only_it_held() {
    let hub = Arc::new(Hub::default());
    let alone = Subscription::new(vec!["test:call:1".to_owned(), "test:shared".to_owned()]);
    let other = Subscription::new(vec!["test:shared".to_owned()]);
    hub.add(&alone);
    hub.add(&other);
    let (closing, _closed) = mpsc::unbounded_channel();
    let stream = Subscriber {
        subscription: Arc::clone(&alone),
        hub: Arc::clone(&hub),
        closing,
    };

    drop(stream);

    let subscriptions = hub.subscriptions();
    let mut indexed: Vec<_> = subscriptions.by_channel.keys().cloned().collect();
    indexed.sort();
    assert_eq!(
        (subscriptions.all.len(), indexed),
        (1, vec!["test:shared".to_owned()])
    );
}
