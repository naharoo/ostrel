use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_backend::Backend;
use ostrel_backend::types::{Channel, Event, QueueGroup, Seq};
use ostrel_gateway_proto::identifiers::OpId;

use super::*;
use crate::backend::PostgresBackend;
use crate::notices::{NOTICE_CHANNELS, notice_channel, notice_prefix};
use crate::schema::SchemaName;
use crate::settings::PostgresSettings;
use crate::test_server::TestServer;

const LISTEN_CONNECTIONS: &str =
    "SELECT count(*) FROM pg_stat_activity WHERE application_name = 'ostrel-listen'";

fn settings(server: &TestServer, schema: &str) -> PostgresSettings {
    PostgresSettings::new(
        &server.url,
        None,
        SchemaName::new(schema).unwrap(),
        NonZeroU32::new(2).unwrap(),
        Duration::from_secs(5),
    )
    .unwrap()
}

async fn listening(server: &TestServer) -> i64 {
    let (client, connection) = tokio_postgres::connect(&server.url, NoTls).await.unwrap();
    let driver = tokio::spawn(connection);
    let rows = client.query_typed(LISTEN_CONNECTIONS, &[]).await.unwrap();
    drop(client);
    drop(driver.await);
    rows.first().unwrap().get::<_, i64>(0)
}

#[tokio::test]
async fn a_node_opens_the_listen_connections_it_was_asked_for_under_the_name_an_operator_finds_them_by()
 {
    let server = TestServer::start("15-alpine").await.unwrap();

    let backend = PostgresBackend::connect(
        settings(&server, "ostrel")
            .with_listen_connections(NonZeroU32::new(2).unwrap())
            .unwrap(),
    )
    .await
    .unwrap();

    assert_eq!(listening(&server).await, 2);
    drop(backend);
}

#[tokio::test]
async fn dropping_the_backend_closes_its_listen_connections() {
    let server = TestServer::start("15-alpine").await.unwrap();
    let backend = PostgresBackend::connect(settings(&server, "ostrel"))
        .await
        .unwrap();
    assert_eq!(listening(&server).await, 1);

    drop(backend);

    let closed = tokio::time::timeout(Duration::from_secs(30), async {
        while listening(&server).await != 0 {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await;
    assert!(closed.is_ok(), "a listen connection outlived the Backend");
}

#[tokio::test]
async fn a_start_on_an_unreachable_listen_url_is_refused_as_unreachable() {
    let server = TestServer::start("15-alpine").await.unwrap();
    let unreachable = server.url.replace(&server.port.to_string(), "1");
    let refused = PostgresBackend::connect(
        settings(&server, "ostrel")
            .with_listen_url(&unreachable, None)
            .unwrap(),
    )
    .await
    .err()
    .unwrap();

    assert!(
        matches!(refused, ConnectError::Unreachable { .. }),
        "{refused:?}"
    );
}

#[tokio::test]
async fn a_start_whose_listen_url_names_another_database_is_refused_because_its_notice_never_arrives()
 {
    let server = TestServer::start("15-alpine").await.unwrap();
    let other = {
        let (client, connection) = tokio_postgres::connect(&server.url, NoTls).await.unwrap();
        let driver = tokio::spawn(connection);
        client
            .batch_execute("CREATE DATABASE elsewhere")
            .await
            .unwrap();
        drop(client);
        drop(driver.await);
        format!(
            "{}/elsewhere",
            server.url.strip_suffix("/postgres").unwrap()
        )
    };

    let refused = PostgresBackend::connect(
        settings(&server, "ostrel")
            .with_listen_url(&other, None)
            .unwrap(),
    )
    .await
    .err()
    .unwrap();

    assert!(
        matches!(
            refused,
            ConnectError::NoticeNotReceived { within } if within == Duration::from_secs(5)
        ),
        "{refused:?}"
    );
}

#[tokio::test]
async fn a_node_on_the_oldest_server_publishes_and_hears_its_own_notice() {
    let server = TestServer::start("15-alpine").await.unwrap();
    let backend = PostgresBackend::connect(settings(&server, "ostrel"))
        .await
        .unwrap();
    backend
        .migrate(ostrel_backend::LAYOUT_VERSION)
        .await
        .unwrap();
    let mut events = backend.subscribe(&[Channel::Contracts]).await.unwrap();
    let event = Event::ContractsChanged { seq: Seq::from(3) };

    backend
        .notify(Channel::Contracts, event.clone())
        .await
        .unwrap();

    let arrived = tokio::time::timeout(
        Duration::from_secs(30),
        std::future::poll_fn(|cx| events.as_mut().poll_next(cx)),
    )
    .await
    .unwrap();
    assert_eq!(arrived, Some(event));
}

/// Enough names that the server's hash, which never changes, reaches all sixteen Postgres channels.
const CHANNELS_TO_SPREAD: u32 = 256;

#[tokio::test]
async fn the_notices_of_many_channels_are_spread_over_the_postgres_channels_of_the_deployment() {
    let server = TestServer::start("15-alpine").await.unwrap();
    let backend = PostgresBackend::connect(settings(&server, "ostrel"))
        .await
        .unwrap();
    backend
        .migrate(ostrel_backend::LAYOUT_VERSION)
        .await
        .unwrap();
    let (client, connection) = tokio_postgres::connect(&server.url, NoTls).await.unwrap();
    let (sender, mut received) = mpsc::unbounded_channel();
    let driver = drive(connection, sender);
    let prefix = notice_prefix(&SchemaName::new("ostrel").unwrap());
    let listens: Vec<String> = (0..NOTICE_CHANNELS)
        .map(|index| format!("LISTEN \"{}\"", notice_channel(&prefix, index)))
        .collect();
    client.batch_execute(&listens.join("; ")).await.unwrap();
    let op: OpId = "acme.orders.v1.Orders/Create".parse().unwrap();

    for number in 0..CHANNELS_TO_SPREAD {
        let group = QueueGroup::Group(format!("group{number}").parse().unwrap());
        backend
            .notify(
                Channel::Queue {
                    op: op.clone(),
                    group: group.clone(),
                },
                Event::Enqueued {
                    op: op.clone(),
                    group,
                },
            )
            .await
            .unwrap();
    }
    client.simple_query("SELECT 1").await.unwrap();
    let mut used = std::collections::BTreeSet::new();
    while let Ok((channel, _payload)) = received.try_recv() {
        used.insert(channel);
    }

    let every_channel: std::collections::BTreeSet<String> = (0..NOTICE_CHANNELS)
        .map(|index| notice_channel(&prefix, index))
        .collect();
    assert_eq!(
        used, every_channel,
        "{CHANNELS_TO_SPREAD} channels must use each of the {NOTICE_CHANNELS} Postgres channels"
    );
    driver.abort();
}
