//! Notifications against real servers: what a node publishes reaches the subscribers of every node on its
//! deployment and of no other, a listen connection that is lost is told as `Interrupted` and `Resumed` and nothing
//! published while it was down is claimed, the start is refused where `LISTEN` cannot work, and a node whose
//! notifications are off subscribes to nothing and still publishes for the others. Every wait is for a condition
//! the test names, and ends by a bound that calls the test hung.

mod proxy;

use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_backend::types::{Channel, Delivery, Event, EventStream, NodeInfo, QueueGroup, Seq};
use ostrel_backend::{Backend, BackendError, BoxError, LAYOUT_VERSION};
use ostrel_backend_postgres::{
    PostgresBackend, PostgresBackendError, PostgresSettings, SchemaName,
};
use ostrel_gateway_proto::identifiers::{AttemptNumber, AttemptRef, Branch, CallId, OpId};
use ostrel_values::{NodeId, Ts};
use proxy::Proxy;

use crate::contention::CONDITION_WITHIN;
use crate::support::{self, NEWEST, Running, Variant};

const LISTEN_CONNECTIONS: &str =
    "SELECT count(*) FROM pg_stat_activity WHERE application_name = 'ostrel-listen'";
const COMMAND_TIMEOUT: Duration = Duration::from_secs(1);

fn changed(seq: u64) -> Event {
    Event::ContractsChanged {
        seq: Seq::from(seq),
    }
}

fn interrupted() -> Event {
    Event::Delivery(Delivery::Interrupted)
}

fn resumed() -> Event {
    Event::Delivery(Delivery::Resumed)
}

fn schema_name() -> String {
    format!("notices_{}", uuid::Uuid::now_v7().simple())
}

/// A migrated node on a schema of its own, as `settings` reach the server.
async fn node(settings: PostgresSettings) -> Result<PostgresBackend, BoxError> {
    let backend = PostgresBackend::connect(settings).await?;
    backend.migrate(LAYOUT_VERSION).await?;
    Ok(backend)
}

async fn plain_node(running: &Running, schema: &str) -> Result<PostgresBackend, BoxError> {
    node(running.settings(schema)?).await
}

/// The next event of `events`, or an error once the bound that calls the test hung has passed.
async fn next(events: &mut EventStream) -> Result<Event, BoxError> {
    let arrived = tokio::time::timeout(
        CONDITION_WITHIN,
        std::future::poll_fn(|cx| events.as_mut().poll_next(cx)),
    )
    .await?;
    arrived.ok_or_else(|| "the subscription ended".into())
}

/// What `events` holds at this moment, nothing if it holds nothing.
async fn held(events: &mut EventStream) -> Option<Event> {
    std::future::poll_fn(|cx| match events.as_mut().poll_next(cx) {
        std::task::Poll::Ready(event) => std::task::Poll::Ready(event),
        std::task::Poll::Pending => std::task::Poll::Ready(None),
    })
    .await
}

async fn listen_connections(running: &Running) -> Result<String, BoxError> {
    support::ask(running.admin_url(), LISTEN_CONNECTIONS).await
}

fn address_of(url: &str) -> Result<&str, BoxError> {
    let after_credentials = url.split_once('@').ok_or("the URL has no credentials")?.1;
    Ok(after_credentials
        .split_once('/')
        .ok_or("the URL names no database")?
        .0)
}

/// `url` with the host and port `address`.
fn reaching(url: &str, address: &str) -> Result<String, BoxError> {
    Ok(url.replace(address_of(url)?, address))
}

/// Settings whose commands go to `running` directly and whose listen connections go through `proxy`.
fn settings_listening_through(
    running: &Running,
    proxy: &Proxy,
    schema: &str,
) -> Result<PostgresSettings, BoxError> {
    settings_listening_through_within(running, proxy, schema, COMMAND_TIMEOUT)
}

/// Settings whose commands go through `commands`, and whose listen connections go to the same place.
fn settings_commanding_through(
    running: &Running,
    commands: &Proxy,
    schema: &str,
) -> Result<PostgresSettings, BoxError> {
    settings_commanding_through_pool_of(running, commands, schema, 4)
}

/// As [`settings_commanding_through`], with `size` command connections.
fn settings_commanding_through_pool_of(
    running: &Running,
    commands: &Proxy,
    schema: &str,
    size: u32,
) -> Result<PostgresSettings, BoxError> {
    Ok(PostgresSettings::new(
        &reaching(running.admin_url(), &commands.address())?,
        None,
        SchemaName::new(schema)?,
        NonZeroU32::new(size).ok_or("a pool needs a connection")?,
        COMMAND_TIMEOUT,
    )?)
}

/// A node that commands go to `running` directly and whose listen connections go through `proxy`.
async fn node_listening_through(
    running: &Running,
    proxy: &Proxy,
    schema: &str,
) -> Result<PostgresBackend, BoxError> {
    node(settings_listening_through(running, proxy, schema)?).await
}

/// Until `proxy` has accepted `count` connections.
async fn until_accepted(proxy: &Proxy, count: usize) -> Result<(), BoxError> {
    tokio::time::timeout(CONDITION_WITHIN, async {
        while proxy.accepted() < count {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await?;
    Ok(())
}

#[tokio::test]
async fn what_one_node_publishes_reaches_a_subscriber_on_another() {
    let running = support::start(Variant::Plain, NEWEST).await.unwrap();
    let schema = schema_name();
    let publishing = plain_node(&running, &schema).await.unwrap();
    let listening = plain_node(&running, &schema).await.unwrap();
    let mut events = listening.subscribe(&[Channel::Contracts]).await.unwrap();

    publishing
        .notify(Channel::Contracts, changed(5))
        .await
        .unwrap();

    assert_eq!(next(&mut events).await.unwrap(), changed(5));
}

#[tokio::test]
async fn deployments_in_one_database_do_not_hear_each_other() {
    let running = support::start(Variant::Plain, NEWEST).await.unwrap();
    let ours = plain_node(&running, &schema_name()).await.unwrap();
    let theirs = plain_node(&running, &schema_name()).await.unwrap();
    let mut events = ours.subscribe(&[Channel::Contracts]).await.unwrap();

    theirs.notify(Channel::Contracts, changed(1)).await.unwrap();
    ours.notify(Channel::Contracts, changed(2)).await.unwrap();

    assert_eq!(next(&mut events).await.unwrap(), changed(2));
    assert_eq!(held(&mut events).await, None);
}

#[tokio::test]
async fn a_node_whose_notifications_are_off_subscribes_to_nothing_and_publishes_for_the_others() {
    let running = support::start(Variant::Plain, NEWEST).await.unwrap();
    let schema = schema_name();
    let off = node(running.settings(&schema).unwrap().without_notifications())
        .await
        .unwrap();
    let on = plain_node(&running, &schema).await.unwrap();
    let mut events = on.subscribe(&[Channel::Contracts]).await.unwrap();

    let refused = off.subscribe(&[Channel::Contracts]).await.err().unwrap();
    off.notify(Channel::Contracts, changed(5)).await.unwrap();

    assert_eq!(
        refused.to_string(),
        "backend rejected the request as invalid: backend.postgres.notifications.enabled is false, so the Backend holds no subscription"
    );
    assert_eq!(next(&mut events).await.unwrap(), changed(5));
    assert!(!off.capabilities().notifications);
    assert_eq!(listen_connections(&running).await.unwrap(), "1");
}

#[tokio::test]
async fn a_node_whose_notifications_are_off_unsubscribes_from_nothing_and_still_refuses_an_empty_list()
 {
    let running = support::start(Variant::Plain, NEWEST).await.unwrap();
    let off = node(
        running
            .settings(&schema_name())
            .unwrap()
            .without_notifications(),
    )
    .await
    .unwrap();

    let unsubscribed = off.unsubscribe(&[Channel::Contracts]).await;
    let empty = off.unsubscribe(&[]).await.unwrap_err();

    assert!(unsubscribed.is_ok(), "{unsubscribed:?}");
    assert!(matches!(empty, BackendError::Invalid { .. }), "{empty:?}");
}

#[tokio::test]
async fn a_node_with_notifications_on_listens_on_one_connection_and_one_that_is_off_on_none() {
    let running = support::start(Variant::Plain, NEWEST).await.unwrap();
    let off = node(
        running
            .settings(&schema_name())
            .unwrap()
            .without_notifications(),
    )
    .await
    .unwrap();
    let before = listen_connections(&running).await.unwrap();

    let _on = plain_node(&running, &schema_name()).await.unwrap();

    assert_eq!(
        (before, listen_connections(&running).await.unwrap()),
        ("0".to_owned(), "1".to_owned())
    );
    drop(off);
}

#[tokio::test]
async fn a_notice_longer_than_postgres_takes_is_refused_as_invalid_and_nothing_is_sent() {
    let running = support::start(Variant::Plain, NEWEST).await.unwrap();
    let backend = plain_node(&running, &schema_name()).await.unwrap();
    let node_id = NodeId::generate();
    let mut events = backend.subscribe(&[Channel::Node(node_id)]).await.unwrap();
    let cancel = |reason: String| Event::CancelAttempt {
        attempt: AttemptRef {
            call_id: CallId::generate(),
            branch: Branch::Unicast,
            attempt: AttemptNumber::FIRST,
        },
        reason,
    };

    let refused = backend
        .notify(Channel::Node(node_id), cancel("r".repeat(8000)))
        .await
        .unwrap_err();
    let sentinel = cancel("after".to_owned());
    backend
        .notify(Channel::Node(node_id), sentinel.clone())
        .await
        .unwrap();

    assert!(
        matches!(&refused, BackendError::Invalid { detail } if detail.starts_with("a notice of ") && detail.ends_with(" bytes is longer than the 7999 bytes Postgres takes")),
        "{refused:?}"
    );
    assert_eq!(next(&mut events).await.unwrap(), sentinel);
}

#[tokio::test]
async fn with_a_direct_listen_url_behind_a_pooler_notifications_are_delivered() {
    let running = support::start(Variant::PgBouncerWithDirectListenUrl, NEWEST)
        .await
        .unwrap();
    let backend = plain_node(&running, &schema_name()).await.unwrap();
    let mut events = backend.subscribe(&[Channel::Membership]).await.unwrap();
    let op: OpId = "acme.orders.v1.Orders/Create".parse().unwrap();

    backend
        .notify(
            Channel::Membership,
            Event::MembershipChanged { op: op.clone() },
        )
        .await
        .unwrap();

    assert_eq!(
        next(&mut events).await.unwrap(),
        Event::MembershipChanged { op }
    );
    assert!(backend.capabilities().notifications);
}

#[tokio::test]
async fn a_start_whose_notice_does_not_arrive_is_refused_naming_the_notifications_setting() {
    let running = support::start(Variant::PgBouncer, NEWEST).await.unwrap();
    let settings = PostgresSettings::new(
        running.node_url(),
        None,
        SchemaName::new(&schema_name()).unwrap(),
        NonZeroU32::new(4).unwrap(),
        COMMAND_TIMEOUT,
    )
    .unwrap();

    let refused = PostgresBackend::connect(settings).await.err().unwrap();

    assert_eq!(
        refused.to_string(),
        "a notice sent on a Postgres connection did not arrive on a connection that listens within 1s; \
         LISTEN does not work through a transaction pooler or on another database: set \
         backend.postgres.notifications.enabled to false, or give backend.postgres.notifications.url \
         a URL that reaches the server directly"
    );
}

#[tokio::test]
async fn a_listen_connection_that_is_lost_is_interrupted_and_resumed_and_delivers_again() {
    let running = support::start(Variant::Plain, NEWEST).await.unwrap();
    let proxy = Proxy::start(address_of(running.admin_url()).unwrap())
        .await
        .unwrap();
    let schema = schema_name();
    let backend = node_listening_through(&running, &proxy, &schema)
        .await
        .unwrap();
    let mut events = backend.subscribe(&[Channel::Contracts]).await.unwrap();

    proxy.cut();
    let first = next(&mut events).await.unwrap();
    let second = next(&mut events).await.unwrap();
    backend
        .notify(Channel::Contracts, changed(3))
        .await
        .unwrap();

    assert_eq!((first, second), (interrupted(), resumed()));
    assert_eq!(next(&mut events).await.unwrap(), changed(3));
    assert_eq!(held(&mut events).await, None);
}

#[tokio::test]
async fn what_was_published_while_the_listen_connection_was_down_is_not_claimed_and_resumed_says_so()
 {
    let running = support::start(Variant::Plain, NEWEST).await.unwrap();
    let proxy = Proxy::start(address_of(running.admin_url()).unwrap())
        .await
        .unwrap();
    let schema = schema_name();
    let listening = node_listening_through(&running, &proxy, &schema)
        .await
        .unwrap();
    let publishing = plain_node(&running, &schema).await.unwrap();
    let mut events = listening.subscribe(&[Channel::Contracts]).await.unwrap();

    proxy.refuse(true);
    proxy.cut();
    let told_down = next(&mut events).await.unwrap();
    publishing
        .notify(Channel::Contracts, changed(1))
        .await
        .unwrap();
    let held_while_down = held(&mut events).await;
    proxy.refuse(false);
    let told_up = next(&mut events).await.unwrap();
    publishing
        .notify(Channel::Contracts, changed(2))
        .await
        .unwrap();

    assert_eq!(told_down, interrupted());
    assert_eq!(held_while_down, None);
    assert_eq!(told_up, resumed());
    assert_eq!(next(&mut events).await.unwrap(), changed(2));
}

#[tokio::test]
async fn a_subscription_made_while_delivery_is_down_starts_interrupted_and_is_resumed_with_the_rest()
 {
    let running = support::start(Variant::Plain, NEWEST).await.unwrap();
    let proxy = Proxy::start(address_of(running.admin_url()).unwrap())
        .await
        .unwrap();
    let backend = node_listening_through(&running, &proxy, &schema_name())
        .await
        .unwrap();
    let mut early = backend.subscribe(&[Channel::Contracts]).await.unwrap();

    proxy.refuse(true);
    proxy.cut();
    let early_told = next(&mut early).await.unwrap();
    let mut late = backend.subscribe(&[Channel::Membership]).await.unwrap();
    let late_at_the_start = next(&mut late).await.unwrap();
    proxy.refuse(false);

    assert_eq!(early_told, interrupted());
    assert_eq!(late_at_the_start, interrupted());
    assert_eq!(next(&mut early).await.unwrap(), resumed());
    assert_eq!(next(&mut late).await.unwrap(), resumed());
}

#[tokio::test]
async fn a_reconnect_whose_self_test_fails_holds_interrupted_until_one_passes() {
    let running = support::start(Variant::PgBouncer, NEWEST).await.unwrap();
    let direct = address_of(running.admin_url()).unwrap().to_owned();
    let pooled = address_of(running.node_url()).unwrap().to_owned();
    let proxy = Proxy::start(&direct).await.unwrap();
    let backend = node_listening_through(&running, &proxy, &schema_name())
        .await
        .unwrap();
    let mut events = backend.subscribe(&[Channel::Contracts]).await.unwrap();

    proxy.retarget(&pooled);
    let before = proxy.accepted();
    proxy.cut();
    let told_down = next(&mut events).await.unwrap();
    until_accepted(&proxy, before + 2).await.unwrap();
    let held_while_the_self_test_fails = held(&mut events).await;
    proxy.retarget(&direct);
    let told_up = next(&mut events).await.unwrap();

    assert_eq!(told_down, interrupted());
    assert_eq!(held_while_the_self_test_fails, None);
    assert_eq!(told_up, resumed());
    backend
        .notify(Channel::Contracts, changed(4))
        .await
        .unwrap();
    assert_eq!(next(&mut events).await.unwrap(), changed(4));
}

#[tokio::test]
async fn several_listen_connections_deliver_every_channel_and_each_channel_in_order() {
    let running = support::start(Variant::Plain, NEWEST).await.unwrap();
    let backend = node(
        running
            .settings(&schema_name())
            .unwrap()
            .with_listen_connections(NonZeroU32::new(3).unwrap())
            .unwrap(),
    )
    .await
    .unwrap();
    let op: OpId = "acme.orders.v1.Orders/Create".parse().unwrap();
    let queues: Vec<Channel> = (0..40)
        .map(|number| Channel::Queue {
            op: op.clone(),
            group: QueueGroup::Group(format!("group{number}").parse().unwrap()),
        })
        .collect();
    let mut everything = backend.subscribe(&queues).await.unwrap();
    let mut contracts = backend.subscribe(&[Channel::Contracts]).await.unwrap();

    for channel in &queues {
        let Channel::Queue { op, group } = channel else {
            unreachable!("only queue channels are made")
        };
        backend
            .notify(
                channel.clone(),
                Event::Enqueued {
                    op: op.clone(),
                    group: group.clone(),
                },
            )
            .await
            .unwrap();
    }
    for seq in 1..=10 {
        backend
            .notify(Channel::Contracts, changed(seq))
            .await
            .unwrap();
    }

    let mut arrived = Vec::new();
    for _ in &queues {
        arrived.push(next(&mut everything).await.unwrap());
    }
    arrived.sort_by_key(|event| format!("{event:?}"));
    let mut expected: Vec<Event> = queues
        .iter()
        .map(|channel| {
            let Channel::Queue { op, group } = channel else {
                unreachable!("{channel:?}");
            };
            Event::Enqueued {
                op: op.clone(),
                group: group.clone(),
            }
        })
        .collect();
    expected.sort_by_key(|event| format!("{event:?}"));
    assert_eq!(arrived, expected);
    for seq in 1..=10 {
        assert_eq!(next(&mut contracts).await.unwrap(), changed(seq));
    }
    assert_eq!(listen_connections(&running).await.unwrap(), "3");
}

#[tokio::test]
async fn losing_one_of_three_listen_connections_interrupts_and_resumes_every_subscription_once() {
    let running = support::start(Variant::Plain, NEWEST).await.unwrap();
    let backend = node(
        running
            .settings(&schema_name())
            .unwrap()
            .with_listen_connections(NonZeroU32::new(3).unwrap())
            .unwrap(),
    )
    .await
    .unwrap();
    let mut first = backend.subscribe(&[Channel::Contracts]).await.unwrap();
    let mut second = backend.subscribe(&[Channel::Membership]).await.unwrap();

    support::administer(
        running.admin_url(),
        "SELECT pg_terminate_backend(pid) FROM (SELECT pid FROM pg_stat_activity \
         WHERE application_name = 'ostrel-listen' ORDER BY backend_start LIMIT 1) AS one",
    )
    .await
    .unwrap();
    let first_told = (
        next(&mut first).await.unwrap(),
        next(&mut first).await.unwrap(),
    );
    let second_told = (
        next(&mut second).await.unwrap(),
        next(&mut second).await.unwrap(),
    );
    backend
        .notify(Channel::Contracts, changed(9))
        .await
        .unwrap();

    assert_eq!(first_told, (interrupted(), resumed()));
    assert_eq!(second_told, (interrupted(), resumed()));
    assert_eq!(next(&mut first).await.unwrap(), changed(9));
}

#[tokio::test]
async fn a_start_whose_listen_connection_authenticates_and_then_answers_nothing_is_refused_within_the_command_timeout()
 {
    let running = support::start(Variant::Plain, NEWEST).await.unwrap();
    let proxy = Proxy::start(address_of(running.admin_url()).unwrap())
        .await
        .unwrap();
    proxy.silence(true);
    let settings = settings_listening_through(&running, &proxy, &schema_name()).unwrap();

    let started = tokio::time::timeout(CONDITION_WITHIN, PostgresBackend::connect(settings)).await;

    let refused = started
        .expect("the start hung on a listen connection that answers nothing")
        .err()
        .expect("a listen connection that answers nothing was accepted");
    assert_eq!(
        refused.to_string(),
        "a connection that listens for notices answered nothing within 1s; check that \
         backend.postgres.notifications.url reaches the server directly, or set \
         backend.postgres.notifications.enabled to false"
    );
}

#[tokio::test]
async fn a_reopen_that_authenticates_and_then_answers_nothing_fails_and_the_next_one_resumes_delivery()
 {
    let running = support::start(Variant::Plain, NEWEST).await.unwrap();
    let proxy = Proxy::start(address_of(running.admin_url()).unwrap())
        .await
        .unwrap();
    let backend = node_listening_through(&running, &proxy, &schema_name())
        .await
        .unwrap();
    let mut events = backend.subscribe(&[Channel::Contracts]).await.unwrap();

    proxy.silence(true);
    let before = proxy.accepted();
    proxy.cut();
    let told_down = next(&mut events).await.unwrap();
    until_accepted(&proxy, before + 1).await.unwrap();
    proxy.silence(false);
    let told_up = next(&mut events).await.unwrap();
    backend
        .notify(Channel::Contracts, changed(6))
        .await
        .unwrap();

    assert_eq!(told_down, interrupted());
    assert_eq!(told_up, resumed());
    assert_eq!(next(&mut events).await.unwrap(), changed(6));
    assert_eq!(held(&mut events).await, None);
}

#[tokio::test]
async fn a_connection_made_for_migration_opens_no_listen_connection_and_migrates_where_listening_would_fail()
 {
    let running = support::start(Variant::Plain, NEWEST).await.unwrap();
    let proxy = Proxy::start(address_of(running.admin_url()).unwrap())
        .await
        .unwrap();
    proxy.refuse(true);
    let settings = settings_listening_through(&running, &proxy, &schema_name()).unwrap();

    let backend = PostgresBackend::connect_for_migration(settings)
        .await
        .unwrap();
    backend.migrate(LAYOUT_VERSION).await.unwrap();

    assert_eq!(
        backend.layout_version().await.unwrap(),
        Some(LAYOUT_VERSION)
    );
    assert_eq!(proxy.accepted(), 0);
    assert_eq!(listen_connections(&running).await.unwrap(), "0");
}

/// The most bytes of a notice, its channel name included, that Postgres takes: a payload is shorter than 8000.
const MOST_NOTICE_BYTES: usize = 7999;

/// A `CancelAttempt` on `channel` whose notice (the channel's name, the event's name, its fields and the reason,
/// each separated by a tab) is `bytes` long.
fn cancel_of_notice_bytes(channel: &Channel, call_id: CallId, bytes: usize) -> Event {
    let fixed = [
        channel.name(),
        "CancelAttempt".to_owned(),
        call_id.to_string(),
        Branch::Unicast.to_string(),
        AttemptNumber::FIRST.to_string(),
    ];
    let before_the_reason: usize = fixed.iter().map(|part| part.len() + 1).sum();
    Event::CancelAttempt {
        attempt: AttemptRef {
            call_id,
            branch: Branch::Unicast,
            attempt: AttemptNumber::FIRST,
        },
        reason: "r".repeat(bytes - before_the_reason),
    }
}

#[tokio::test]
async fn a_notice_of_exactly_the_most_bytes_postgres_takes_arrives_and_one_byte_more_is_refused() {
    let running = support::start(Variant::Plain, NEWEST).await.unwrap();
    let backend = plain_node(&running, &schema_name()).await.unwrap();
    let channel = Channel::Node(NodeId::generate());
    let mut events = backend
        .subscribe(std::slice::from_ref(&channel))
        .await
        .unwrap();
    let at_the_edge = cancel_of_notice_bytes(&channel, CallId::generate(), MOST_NOTICE_BYTES);
    let one_over = cancel_of_notice_bytes(&channel, CallId::generate(), MOST_NOTICE_BYTES + 1);

    let sent = backend.notify(channel.clone(), at_the_edge.clone()).await;
    let refused = backend.notify(channel.clone(), one_over).await.unwrap_err();

    assert!(sent.is_ok(), "{sent:?}");
    assert_eq!(next(&mut events).await.unwrap(), at_the_edge);
    assert_eq!(
        refused.to_string(),
        "backend rejected the request as invalid: a notice of 8000 bytes is longer than the 7999 bytes Postgres takes"
    );
}

/// How long a node waits for an answer in the scenarios that hold a connection open until the test lets it through:
/// ten times the bound that calls such a test hung, so that no wait of the node ends before the test acts.
const OUT_OF_REACH: Duration = Duration::from_secs(600);

/// Settings as [`settings_listening_through`] gives, with `timeout` as the command timeout.
fn settings_listening_through_within(
    running: &Running,
    proxy: &Proxy,
    schema: &str,
    timeout: Duration,
) -> Result<PostgresSettings, BoxError> {
    Ok(PostgresSettings::new(
        running.admin_url(),
        None,
        SchemaName::new(schema)?,
        NonZeroU32::new(4).ok_or("a pool needs a connection")?,
        timeout,
    )?
    .with_listen_url(&reaching(running.admin_url(), &proxy.address())?, None)?)
}

/// Until `proxy` holds `count` parked connections at once.
async fn until_parked(proxy: &Proxy, count: usize) -> Result<(), BoxError> {
    tokio::time::timeout(CONDITION_WITHIN, async {
        while proxy.parked() < count {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await?;
    Ok(())
}

/// The queue channels, one for each of `connections` listen connections, that the Postgres channels the connection
/// listens on carry: the server hashes a name into one of sixteen Postgres channels, and connection `i` listens
/// on those whose number leaves `i` when divided by the number of connections.
async fn queue_channel_of_each_connection(
    running: &Running,
    connections: u32,
) -> Result<Vec<(Channel, Event)>, BoxError> {
    let op: OpId = "acme.orders.v1.Orders/Create".parse()?;
    let mut found: Vec<Option<(Channel, Event)>> = (0..connections).map(|_| None).collect();
    for number in 0..CHANNELS_TO_SEARCH {
        let group = QueueGroup::Group(format!("group{number}").parse()?);
        let channel = Channel::Queue {
            op: op.clone(),
            group: group.clone(),
        };
        let owner = support::ask(
            running.admin_url(),
            &format!(
                "SELECT ((hashtextextended('{}', 0) & 2147483647) % 16) % {connections}",
                channel.name()
            ),
        )
        .await?
        .parse::<usize>()?;
        let slot = found.get_mut(owner).ok_or("no such connection")?;
        if slot.is_none() {
            let event = Event::Enqueued {
                op: op.clone(),
                group,
            };
            *slot = Some((channel, event));
        }
        if found.iter().all(Option::is_some) {
            break;
        }
    }
    found
        .into_iter()
        .map(|slot| slot.ok_or_else(|| "no channel for a connection".into()))
        .collect()
}

/// How many names are tried to find a channel for each connection; the server's hash, which never changes, finds
/// one for each of three within a few.
const CHANNELS_TO_SEARCH: u32 = 256;

/// Until exactly one connection of the deployment that listens is idle after its probe, which is the last
/// statement it runs before it listens for good. The connection the test never cuts is not counted: `subscribe`
/// settled all three before the cut, so the last statement it ran is the settle's `SELECT 1`, never an `UNLISTEN`.
async fn until_one_listen_connection_finished_its_probe(running: &Running) -> Result<(), BoxError> {
    tokio::time::timeout(CONDITION_WITHIN, async {
        loop {
            let finished = support::ask(
                running.admin_url(),
                "SELECT count(*) FROM pg_stat_activity WHERE application_name = 'ostrel-listen' \
                 AND state = 'idle' AND query LIKE 'UNLISTEN%'",
            )
            .await;
            if matches!(finished.as_deref(), Ok("1")) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await?;
    Ok(())
}

#[tokio::test]
async fn losing_two_of_three_listen_connections_at_once_interrupts_once_and_resumes_once_when_both_are_back()
 {
    let running = support::start(Variant::Plain, NEWEST).await.unwrap();
    let proxy = Proxy::start(address_of(running.admin_url()).unwrap())
        .await
        .unwrap();
    let backend = node(
        settings_listening_through_within(&running, &proxy, &schema_name(), OUT_OF_REACH)
            .unwrap()
            .with_listen_connections(NonZeroU32::new(3).unwrap())
            .unwrap(),
    )
    .await
    .unwrap();
    let owned = queue_channel_of_each_connection(&running, 3).await.unwrap();
    let channels: Vec<Channel> = owned
        .iter()
        .map(|(channel, _event)| channel.clone())
        .collect();
    let mut events = backend.subscribe(&channels).await.unwrap();

    proxy.park(true);
    support::administer(
        running.admin_url(),
        "SELECT pg_terminate_backend(pid) FROM (SELECT pid FROM pg_stat_activity \
         WHERE application_name = 'ostrel-listen' ORDER BY backend_start LIMIT 2) AS two",
    )
    .await
    .unwrap();
    let told_down = next(&mut events).await.unwrap();
    // A connection tells the hub it is down before it makes the attempt the proxy parks, and waits no more than
    // the command timeout, which is out of reach: two parked attempts at once are two connections that are down.
    until_parked(&proxy, 2).await.unwrap();
    let held_while_both_are_down = held(&mut events).await;
    proxy.release(1);
    until_one_listen_connection_finished_its_probe(&running)
        .await
        .unwrap();
    for (channel, event) in &owned {
        backend
            .notify(channel.clone(), event.clone())
            .await
            .unwrap();
    }
    let heard_by_the_two_that_listen = [
        next(&mut events).await.unwrap(),
        next(&mut events).await.unwrap(),
    ];
    let held_while_one_is_down = held(&mut events).await;
    proxy.release(1);
    let told_up = next(&mut events).await.unwrap();
    for (channel, event) in &owned {
        backend
            .notify(channel.clone(), event.clone())
            .await
            .unwrap();
    }
    let mut heard_by_all_three = vec![
        next(&mut events).await.unwrap(),
        next(&mut events).await.unwrap(),
        next(&mut events).await.unwrap(),
    ];

    assert_eq!(told_down, interrupted());
    assert_eq!(held_while_both_are_down, None);
    let published: Vec<Event> = owned.into_iter().map(|(_channel, event)| event).collect();
    for heard in &heard_by_the_two_that_listen {
        assert!(
            published.contains(heard),
            "{heard:?} is no notice that was sent"
        );
    }
    assert_ne!(
        heard_by_the_two_that_listen[0],
        heard_by_the_two_that_listen[1]
    );
    assert_eq!(held_while_one_is_down, None);
    assert_eq!(told_up, resumed());
    heard_by_all_three.sort_by_key(|event| format!("{event:?}"));
    let mut every_notice = published;
    every_notice.sort_by_key(|event| format!("{event:?}"));
    assert_eq!(heard_by_all_three, every_notice);
    assert_eq!(held(&mut events).await, None);
}

#[tokio::test]
async fn a_start_whose_command_connection_authenticates_and_then_answers_nothing_is_refused_within_the_command_timeout()
 {
    let running = support::start(Variant::Plain, NEWEST).await.unwrap();
    let proxy = Proxy::start(address_of(running.admin_url()).unwrap())
        .await
        .unwrap();
    proxy.silence(true);
    let settings = settings_commanding_through(&running, &proxy, &schema_name()).unwrap();

    let started = tokio::time::timeout(CONDITION_WITHIN, PostgresBackend::connect(settings)).await;

    let refused = started
        .expect("the start hung on a command connection that answers nothing")
        .err()
        .expect("a command connection that answers nothing was accepted");
    assert_eq!(
        refused.to_string(),
        "a connection to Postgres answered nothing within 1s; check that backend.postgres.url \
         reaches a server that answers"
    );
}

#[tokio::test]
async fn a_reopen_whose_probe_notice_is_never_answered_fails_and_the_next_one_resumes_delivery() {
    let running = support::start(Variant::Plain, NEWEST).await.unwrap();
    let direct = address_of(running.admin_url()).unwrap().to_owned();
    let commands = Proxy::start(&direct).await.unwrap();
    let listening = Proxy::start(&direct).await.unwrap();
    let backend = node(
        settings_commanding_through(&running, &commands, &schema_name())
            .unwrap()
            .with_listen_url(
                &reaching(running.admin_url(), &listening.address()).unwrap(),
                None,
            )
            .unwrap(),
    )
    .await
    .unwrap();
    let mut events = backend.subscribe(&[Channel::Contracts]).await.unwrap();

    commands.freeze(true);
    let before = listening.accepted();
    listening.cut();
    let told_down = next(&mut events).await.unwrap();
    until_accepted(&listening, before + 2).await.unwrap();
    commands.freeze(false);
    let told_up = next(&mut events).await.unwrap();
    backend
        .notify(Channel::Contracts, changed(5))
        .await
        .unwrap();

    assert_eq!(told_down, interrupted());
    assert_eq!(told_up, resumed());
    assert_eq!(next(&mut events).await.unwrap(), changed(5));
    assert_eq!(held(&mut events).await, None);
}

/// A migrated node whose command pool and listen connections all go through one proxy, which from now on holds
/// every byte: a server that answers nothing.
async fn node_whose_server_has_gone_silent() -> Result<(Running, Proxy, PostgresBackend), BoxError>
{
    let running = support::start(Variant::Plain, NEWEST).await?;
    let commands = Proxy::start(address_of(running.admin_url())?).await?;
    let backend = node(settings_commanding_through(
        &running,
        &commands,
        &schema_name(),
    )?)
    .await?;
    commands.freeze(true);
    Ok((running, commands, backend))
}

#[tokio::test]
async fn a_read_a_server_that_went_silent_never_answers_is_not_executed_within_twice_the_command_timeout()
 {
    let (_running, commands, backend) = node_whose_server_has_gone_silent().await.unwrap();

    let answered = tokio::time::timeout(CONDITION_WITHIN, backend.now()).await;

    let error = answered
        .expect("a read hung on a server that answers nothing")
        .expect_err("a server that answers nothing answered a read");
    assert!(
        matches!(&error, BackendError::NotExecuted { source }
            if source.downcast_ref::<PostgresBackendError>()
                == Some(&PostgresBackendError::CommandUnanswered { within: COMMAND_TIMEOUT * 2 })),
        "{error:?}"
    );
    commands.freeze(false);
    assert!(backend.now().await.is_ok(), "the node serves again");
}

#[tokio::test]
async fn a_write_a_server_that_went_silent_never_answers_is_ambiguous_within_twice_the_command_timeout()
 {
    let (_running, commands, backend) = node_whose_server_has_gone_silent().await.unwrap();

    let answered = tokio::time::timeout(
        CONDITION_WITHIN,
        backend.notify(Channel::Contracts, changed(1)),
    )
    .await;

    let error = answered
        .expect("a write hung on a server that answers nothing")
        .expect_err("a server that answers nothing answered a write");
    assert!(
        matches!(&error, BackendError::Ambiguous { source }
            if source.downcast_ref::<PostgresBackendError>()
                == Some(&PostgresBackendError::CommandUnanswered { within: COMMAND_TIMEOUT * 2 })),
        "{error:?}"
    );
    commands.freeze(false);
    assert!(backend.now().await.is_ok(), "the node serves again");
}

#[tokio::test]
async fn a_function_that_writes_and_a_server_that_went_silent_never_answers_is_ambiguous_within_twice_the_command_timeout()
 {
    let (_running, commands, backend) = node_whose_server_has_gone_silent().await.unwrap();
    let node = NodeInfo {
        node_id: NodeId::generate(),
        version: "1.0.0".to_owned(),
        started_at: Ts::try_from(1_700_000_000_000_000).unwrap(),
        counts: None,
        lease_ends_at: None,
    };

    let answered = tokio::time::timeout(
        CONDITION_WITHIN,
        backend.node_heartbeat(&node, Duration::from_secs(15)),
    )
    .await;

    let error = answered
        .expect("a heartbeat hung on a server that answers nothing")
        .expect_err("a server that answers nothing answered a heartbeat");
    assert!(
        matches!(&error, BackendError::Ambiguous { source }
            if source.downcast_ref::<PostgresBackendError>()
                == Some(&PostgresBackendError::CommandUnanswered { within: COMMAND_TIMEOUT * 2 })),
        "{error:?}"
    );
    commands.freeze(false);
    assert!(backend.now().await.is_ok(), "the node serves again");
}

#[tokio::test]
async fn a_function_that_reads_and_a_server_that_went_silent_never_answers_is_not_executed_within_twice_the_command_timeout()
 {
    let (_running, commands, backend) = node_whose_server_has_gone_silent().await.unwrap();

    let answered = tokio::time::timeout(CONDITION_WITHIN, backend.nodes()).await;

    let error = answered
        .expect("a listing hung on a server that answers nothing")
        .expect_err("a server that answers nothing answered a listing");
    assert!(
        matches!(&error, BackendError::NotExecuted { source }
            if source.downcast_ref::<PostgresBackendError>()
                == Some(&PostgresBackendError::CommandUnanswered { within: COMMAND_TIMEOUT * 2 })),
        "{error:?}"
    );
    commands.freeze(false);
    assert!(backend.now().await.is_ok(), "the node serves again");
}

#[tokio::test]
async fn a_coalesced_read_a_server_that_went_silent_never_answers_keeps_its_cause_within_twice_the_command_timeout()
 {
    let (_running, commands, backend) = node_whose_server_has_gone_silent().await.unwrap();

    let answered =
        tokio::time::timeout(CONDITION_WITHIN, backend.call_status(&CallId::generate())).await;

    let error = answered
        .expect("a read hung on a server that answers nothing")
        .expect_err("a server that answers nothing answered a read");
    assert!(
        matches!(&error, BackendError::NotExecuted { source }
            if source.downcast_ref::<PostgresBackendError>()
                == Some(&PostgresBackendError::CommandUnanswered { within: COMMAND_TIMEOUT * 2 })),
        "{error:?}"
    );
    commands.freeze(false);
    assert!(backend.now().await.is_ok(), "the node serves again");
}

#[tokio::test]
async fn reads_coalesced_into_one_batch_that_a_silent_server_never_answers_are_bound_by_a_command_timeout_each_and_one_more()
 {
    let (_running, commands, backend) = node_whose_server_has_gone_silent().await.unwrap();
    let ids: Vec<CallId> = (0..3).map(|_| CallId::generate()).collect();

    let answered = tokio::time::timeout(CONDITION_WITHIN, async {
        tokio::join!(
            backend.call_status(&ids[0]),
            backend.call_status(&ids[1]),
            backend.call_status(&ids[2]),
        )
    })
    .await
    .expect("a batch of reads hung on a server that answers nothing");

    for error in [answered.0, answered.1, answered.2] {
        let error = error.expect_err("a server that answers nothing answered a read");
        assert!(
            matches!(&error, BackendError::NotExecuted { source }
                if source.downcast_ref::<PostgresBackendError>()
                    == Some(&PostgresBackendError::CommandUnanswered { within: COMMAND_TIMEOUT * 4 })),
            "three reads in one batch are bound by three command timeouts and one more: {error:?}"
        );
    }
    commands.freeze(false);
    assert!(backend.now().await.is_ok(), "the node serves again");
}

/// An administrator's open transaction that holds the sampler table, so that a call that deletes from it waits
/// for the lock until the server cancels its statement at the command timeout.
async fn sampler_locked(
    running: &Running,
    schema: &str,
) -> Result<tokio_postgres::Client, BoxError> {
    let (client, connection) =
        tokio_postgres::connect(running.admin_url(), tokio_postgres::NoTls).await?;
    tokio::spawn(async move {
        drop(connection.await);
    });
    client
        .batch_execute(&format!(
            "BEGIN; LOCK TABLE \"{schema}\".sampler IN ACCESS EXCLUSIVE MODE"
        ))
        .await?;
    Ok(client)
}

fn cancelled_by_the_server(error: &BackendError) -> bool {
    matches!(error, BackendError::NotExecuted { source }
        if source.downcast_ref::<tokio_postgres::Error>().and_then(tokio_postgres::Error::code)
            == Some(&tokio_postgres::error::SqlState::QUERY_CANCELED))
}

/// A node with one command connection, already open, through a proxy.
async fn node_with_one_connection() -> Result<(Running, Proxy, PostgresBackend, String), BoxError> {
    let running = support::start(Variant::Plain, NEWEST).await?;
    let commands = Proxy::start(address_of(running.admin_url())?).await?;
    let schema = schema_name();
    let backend = node(
        settings_commanding_through_pool_of(&running, &commands, &schema, 1)?
            .without_notifications(),
    )
    .await?;
    backend.now().await?;
    Ok((running, commands, backend, schema))
}

#[tokio::test]
async fn a_call_the_server_cancelled_before_it_wrote_stays_not_executed_when_its_rollback_goes_unanswered()
 {
    let (running, commands, backend, schema) = node_with_one_connection().await.unwrap();
    let locker = sampler_locked(&running, &schema).await.unwrap();
    commands.swallow_from("ROLLBACK");

    let answered = tokio::time::timeout(
        CONDITION_WITHIN,
        backend.release_sampler(&NodeId::generate()),
    )
    .await;

    let error = answered
        .expect("a call hung on a rollback the server never answers")
        .expect_err("a call that waited for a lock for ever succeeded");
    assert!(
        cancelled_by_the_server(&error),
        "the server's own refusal is the cause, not that the rollback was silent: {error:?}"
    );
    let opened_before = commands.accepted();
    commands.stop_swallowing();
    locker.batch_execute("ROLLBACK").await.unwrap();
    backend.now().await.unwrap();
    assert_eq!(
        commands.accepted(),
        opened_before + 1,
        "the connection whose rollback went unanswered is never lent again"
    );
}

#[tokio::test]
async fn a_failed_call_rolls_back_and_its_connection_is_lent_again() {
    let (running, commands, backend, schema) = node_with_one_connection().await.unwrap();
    let locker = sampler_locked(&running, &schema).await.unwrap();
    let opened_before = commands.accepted();

    let error = tokio::time::timeout(
        CONDITION_WITHIN,
        backend.release_sampler(&NodeId::generate()),
    )
    .await
    .expect("a call hung on a lock")
    .expect_err("a call that waited for a lock for ever succeeded");
    locker.batch_execute("ROLLBACK").await.unwrap();
    backend.release_sampler(&NodeId::generate()).await.unwrap();

    assert!(cancelled_by_the_server(&error), "{error:?}");
    assert_eq!(
        commands.accepted(),
        opened_before,
        "the rolled back connection served the next call"
    );
}

/// A write that stops, with the server never seeing the message that holds `marker`, until the silence bound
/// ends it; the connection it was on is then never lent again.
async fn a_write_stopped_at(marker: &str) -> Result<(), BoxError> {
    let running = support::start(Variant::Plain, NEWEST).await?;
    let commands = Proxy::start(address_of(running.admin_url())?).await?;
    let backend = node(
        settings_commanding_through_pool_of(&running, &commands, &schema_name(), 1)?
            .without_notifications(),
    )
    .await?;
    backend.now().await?;
    commands.swallow_from(marker);

    let stopped = tokio::time::timeout(
        CONDITION_WITHIN,
        backend.notify(Channel::Contracts, changed(1)),
    )
    .await
    .map_err(|_elapsed| "a write hung on a server that answers nothing")?;
    let opened_before = commands.accepted();
    commands.stop_swallowing();
    backend.now().await?;

    assert!(
        matches!(&stopped, Err(BackendError::Ambiguous { .. })),
        "{stopped:?}"
    );
    assert_eq!(commands.accepted(), opened_before + 1);
    Ok(())
}

#[tokio::test]
async fn a_write_stopped_while_its_transaction_opens_never_lends_the_connection_again() {
    a_write_stopped_at("BEGIN ISOLATION").await.unwrap();
}

#[tokio::test]
async fn a_write_stopped_while_its_function_runs_never_lends_the_connection_again() {
    a_write_stopped_at("SELECT * FROM").await.unwrap();
}

#[tokio::test]
async fn a_write_stopped_while_its_transaction_commits_never_lends_the_connection_again() {
    a_write_stopped_at("COMMIT").await.unwrap();
}

#[tokio::test]
async fn a_connection_that_went_silent_is_never_lent_again_and_the_next_command_opens_another() {
    let running = support::start(Variant::Plain, NEWEST).await.unwrap();
    let commands = Proxy::start(address_of(running.admin_url()).unwrap())
        .await
        .unwrap();
    // Notifications are off so that the accepted count holds only the pool's connections: a listener that
    // notices the freeze would reopen its own through the same proxy.
    let backend = node(
        settings_commanding_through_pool_of(&running, &commands, &schema_name(), 1)
            .unwrap()
            .without_notifications(),
    )
    .await
    .unwrap();
    commands.freeze(true);
    tokio::time::timeout(CONDITION_WITHIN, backend.now())
        .await
        .expect("a read hung on a server that answers nothing")
        .expect_err("a server that answers nothing answered a read");
    let opened_before = commands.accepted();

    commands.freeze(false);
    backend.now().await.unwrap();

    assert_eq!(commands.accepted(), opened_before + 1);
}

#[tokio::test]
async fn a_connection_a_migration_found_silent_is_never_lent_again() {
    let running = support::start(Variant::Plain, NEWEST).await.unwrap();
    let commands = Proxy::start(address_of(running.admin_url()).unwrap())
        .await
        .unwrap();
    // Notifications are off so that the accepted count holds only the pool's connections: a listener that
    // notices the freeze would reopen its own through the same proxy.
    let backend = node(
        settings_commanding_through_pool_of(&running, &commands, &schema_name(), 1)
            .unwrap()
            .without_notifications(),
    )
    .await
    .unwrap();
    commands.freeze(true);
    tokio::time::timeout(CONDITION_WITHIN, backend.migrate(LAYOUT_VERSION))
        .await
        .expect("a migration hung on a server that answers nothing")
        .expect_err("a server that answers nothing answered a migration");
    let opened_before = commands.accepted();

    commands.freeze(false);
    backend.now().await.unwrap();

    assert_eq!(commands.accepted(), opened_before + 1);
}

/// The part of the migration whose statements the test keeps from the server, read from the same file `migrate`
/// sends, so the bound the test expects is computed from the same text.
const A_LATER_PART: &str = include_str!("../../src/sql/expiry.sql");

#[tokio::test]
async fn a_part_of_a_migration_the_server_never_answers_fails_bounded_by_the_parts_statements() {
    let running = support::start(Variant::Plain, NEWEST).await.unwrap();
    let commands = Proxy::start(address_of(running.admin_url()).unwrap())
        .await
        .unwrap();
    let backend = PostgresBackend::connect(
        settings_commanding_through_pool_of(&running, &commands, &schema_name(), 1)
            .unwrap()
            .without_notifications(),
    )
    .await
    .unwrap();
    // The migration passes BEGIN, the advisory lock, the schema and the earlier parts, and goes silent exactly
    // at the part that holds this marker: the proxy swallows the batch that carries it, so only the client's own
    // bound on that part can end the wait.
    commands.swallow_from("expiry_claims_lapsing");

    let answered = tokio::time::timeout(CONDITION_WITHIN, backend.migrate(LAYOUT_VERSION)).await;

    let statements =
        u32::try_from(A_LATER_PART.matches(';').count() + 1).expect("a part's statements count");
    let error = answered
        .expect("a migration hung on a part the server never answers")
        .expect_err("a part the server never saw was answered");
    assert!(
        matches!(&error, BackendError::Ambiguous { source }
        if source.downcast_ref::<PostgresBackendError>()
            == Some(&PostgresBackendError::CommandUnanswered {
                within: COMMAND_TIMEOUT * (statements + 1),
            })),
        "{error:?}"
    );
}

#[tokio::test]
async fn a_migration_a_server_that_went_silent_never_answers_is_ambiguous_within_twice_the_command_timeout()
 {
    let (_running, commands, backend) = node_whose_server_has_gone_silent().await.unwrap();

    let answered = tokio::time::timeout(CONDITION_WITHIN, backend.migrate(LAYOUT_VERSION)).await;

    let error = answered
        .expect("a migration hung on a server that answers nothing")
        .expect_err("a server that answers nothing answered a migration");
    assert!(
        matches!(&error, BackendError::Ambiguous { source }
            if source.downcast_ref::<PostgresBackendError>()
                == Some(&PostgresBackendError::CommandUnanswered { within: COMMAND_TIMEOUT * 2 })),
        "{error:?}"
    );
    commands.freeze(false);
    assert!(
        backend.migrate(LAYOUT_VERSION).await.is_ok(),
        "the migration is repeated once the server answers"
    );
}

/// The message of the server's refusal, if it refuses, when `sql` is run as the superuser.
async fn refusal_of(running: &Running, sql: &str) -> Option<String> {
    let error = support::administer(running.admin_url(), sql).await.err()?;
    let refusal = error
        .downcast_ref::<tokio_postgres::Error>()?
        .as_db_error()?
        .message()
        .to_owned();
    Some(refusal)
}

#[tokio::test]
async fn a_notice_with_a_null_field_or_channel_is_refused_by_the_server_and_never_sent_with_its_fields_shifted()
 {
    let running = support::start(Variant::Plain, NEWEST).await.unwrap();
    let schema = schema_name();
    let backend = plain_node(&running, &schema).await.unwrap();
    let mut events = backend.subscribe(&[Channel::Contracts]).await.unwrap();
    let field = |event: &str| Some(format!("the {event} notice has a NULL field"));
    let cases = [
        ("publish_contracts_changed(NULL)", field("ContractsChanged")),
        (
            "publish_membership_changed(NULL)",
            field("MembershipChanged"),
        ),
        ("publish_enqueued(NULL, 'default')", field("Enqueued")),
        ("publish_enqueued('acme', NULL)", field("Enqueued")),
        (
            "publish_call_changed(NULL, 'Running')",
            field("CallChanged"),
        ),
        ("publish_call_changed('c', NULL)", field("CallChanged")),
        (
            "publish_stream_activity(NULL, 'up')",
            field("StreamActivity"),
        ),
        (
            "publish_stream_activity('c', NULL)",
            field("StreamActivity"),
        ),
        (
            "publish_cancel_attempt('n', NULL, '', 1, 'r')",
            field("CancelAttempt"),
        ),
        (
            "publish_cancel_attempt('n', 'c', NULL, 1, 'r')",
            field("CancelAttempt"),
        ),
        (
            "publish_cancel_attempt('n', 'c', '', NULL, 'r')",
            field("CancelAttempt"),
        ),
        (
            "publish_cancel_attempt('n', 'c', '', 1, NULL)",
            field("CancelAttempt"),
        ),
        (
            "publish_cancel_attempt(NULL, 'c', '', 1, 'r')",
            Some("a notice has a NULL channel".to_owned()),
        ),
    ];

    let mut refusals = Vec::new();
    for (call, _expected) in &cases {
        refusals.push(refusal_of(&running, &format!("SELECT {schema}.{call}")).await);
    }
    backend
        .notify(Channel::Contracts, changed(8))
        .await
        .unwrap();

    let expected: Vec<Option<String>> = cases
        .into_iter()
        .map(|(_call, expected)| expected)
        .collect();
    assert_eq!(refusals, expected);
    assert_eq!(next(&mut events).await.unwrap(), changed(8));
}

#[tokio::test]
async fn a_notice_sent_with_no_channel_or_no_payload_is_refused_naming_which_is_null() {
    let running = support::start(Variant::Plain, NEWEST).await.unwrap();
    let schema = schema_name();
    let _backend = plain_node(&running, &schema).await.unwrap();

    let no_channel = refusal_of(
        &running,
        &format!("SELECT {schema}.publish_event(NULL, 'x')"),
    )
    .await;
    let no_payload = refusal_of(
        &running,
        &format!("SELECT {schema}.publish_event('c', NULL)"),
    )
    .await;

    assert_eq!(no_channel.as_deref(), Some("a notice has a NULL channel"));
    assert_eq!(no_payload.as_deref(), Some("a notice has a NULL payload"));
}
