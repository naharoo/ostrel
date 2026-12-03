use std::future::poll_fn;
use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_proto::identifiers::OpId;

use super::*;
use crate::keys::KeyPrefix;
use crate::settings::RedisTarget;
use crate::test_support::{CapturedLog, TestRedis};

const WAIT: Duration = Duration::from_secs(5);

fn create() -> OpId {
    "acme.orders.v1.Orders/Create".parse().unwrap()
}

async fn open(redis: &TestRedis, prefix: &str) -> Notifications {
    let pool = CommandPool::open(
        RedisTarget::standalone(&redis.url).unwrap(),
        NonZeroU32::new(1).unwrap(),
        WAIT,
    )
    .await
    .unwrap();
    Notifications::open(&pool, Keys::new(KeyPrefix::new(prefix).unwrap()))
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
    let subscription = subscriptions.first()?.upgrade()?;
    subscription.inbox().events.back().cloned()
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
    let call_id = ostrel_proto::identifiers::CallId::generate();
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
    let call_id = ostrel_proto::identifiers::CallId::generate();
    let payload = format!(
        r#"{{"event":"CancelAttempt","call_id":"{call_id}","branch":"","attempt":"2","reason":"caller gave up"}}"#
    );

    assert_eq!(
        decode_event(payload.as_bytes()),
        Ok(Event::CancelAttempt {
            attempt: ostrel_proto::identifiers::AttemptRef {
                call_id,
                branch: ostrel_proto::identifiers::Branch::Unicast,
                attempt: ostrel_proto::identifiers::AttemptNumber::try_from(2).unwrap(),
            },
            reason: "caller gave up".to_owned(),
        })
    );
}

#[test]
fn a_cancel_of_an_attempt_with_an_invalid_attempt_is_no_event() {
    let call_id = ostrel_proto::identifiers::CallId::generate();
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
    let call_id = ostrel_proto::identifiers::CallId::generate();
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
    assert_eq!(notifications.hub.subscriptions().len(), 1);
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
    let _default = tracing::subscriber::set_default(subscriber);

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
    let subscription = Arc::new(Subscription {
        channels: vec!["test:contracts".to_owned()],
        inbox: Mutex::new(Inbox::default()),
    });
    hub.add(&subscription);

    hub.receive(PushInfo {
        kind: redis::PushKind::Subscribe,
        data: vec![
            redis::Value::BulkString(b"test:contracts".to_vec()),
            redis::Value::Int(1),
        ],
    });

    assert!(subscription.inbox().events.is_empty());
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
