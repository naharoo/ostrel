use std::collections::BTreeSet;
use std::num::NonZeroU32;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use ostrel_backend::BackendError;

use super::*;
use crate::error::ConnectError;
use crate::settings::RedisTarget;
use crate::test_support::TestRedis;

/// The failure bound of a wait on a push; the pool itself runs with a command timeout no delay reaches.
const FAILURE_BOUND: Duration = Duration::from_secs(60);
const TIMEOUT: Duration = crate::test_support::COMMAND_TIMEOUT;

fn size(connections: u32) -> NonZeroU32 {
    NonZeroU32::new(connections).unwrap()
}

async fn open(redis: &TestRedis, connections: u32, timeout: Duration) -> CommandPool {
    CommandPool::open(
        RedisTarget::standalone(&redis.url).unwrap(),
        size(connections),
        timeout,
    )
    .await
    .unwrap()
}

/// The ids of the clients connected to the server now, whoever opened them.
async fn connected_client_ids(redis: &TestRedis) -> BTreeSet<i64> {
    let clients: String = redis::cmd("CLIENT")
        .arg("LIST")
        .query_async(&mut redis.admin().await)
        .await
        .unwrap();
    clients
        .lines()
        .map(|client| {
            let id = client.split_whitespace().next().unwrap();
            id.strip_prefix("id=").unwrap().parse().unwrap()
        })
        .collect()
}

/// The server-side id of each connection the pool lends, one round of the pool.
async fn pool_client_ids(pool: &CommandPool, connections: u32) -> BTreeSet<i64> {
    let mut ids = BTreeSet::new();
    for _ in 0..connections {
        let mut connection = pool.connection().await.unwrap();
        ids.insert(
            connection
                .query(redis::cmd("CLIENT").arg("ID"))
                .await
                .unwrap(),
        );
    }
    ids
}

async fn kill_pool_connections(redis: &TestRedis) {
    redis::cmd("CLIENT")
        .arg("KILL")
        .arg("TYPE")
        .arg("normal")
        .arg("SKIPME")
        .arg("yes")
        .query_async::<()>(&mut redis.admin().await)
        .await
        .unwrap();
}

async fn ping(pool: &CommandPool) -> Result<String, BackendError> {
    let mut connection = pool.connection().await?;
    connection
        .query(&redis::cmd("PING"))
        .await
        .map_err(crate::error::command_failed)
}

#[tokio::test]
async fn opens_every_command_connection_at_startup() {
    let redis = TestRedis::start().await;

    let pool = open(&redis, 3, TIMEOUT).await;
    let connected_after_open = connected_client_ids(&redis).await;
    let used = pool_client_ids(&pool, 3).await;

    assert_eq!(used.len(), 3, "{used:?}");
    assert!(
        used.is_subset(&connected_after_open),
        "{used:?} were not all connected before first use: {connected_after_open:?}"
    );
}

#[tokio::test]
async fn runs_commands_over_resp3() {
    let redis = TestRedis::start().await;
    let pool = open(&redis, 1, TIMEOUT).await;

    let mut connection = pool.connection().await.unwrap();
    let info: String = connection
        .query(redis::cmd("CLIENT").arg("INFO"))
        .await
        .unwrap();

    assert!(
        info.split_whitespace().any(|field| field == "resp=3"),
        "{info}"
    );
}

#[tokio::test]
async fn fails_to_open_when_redis_is_unreachable() {
    let (_held, address) = crate::test_support::refusing();
    let target = RedisTarget::standalone(&format!("redis://{address}")).unwrap();
    let error = CommandPool::open(target, size(1), TIMEOUT)
        .await
        .err()
        .unwrap();

    let ConnectError::Unreachable { source } = &error else {
        panic!("expected Redis to be unreachable, got {error:?}");
    };
    assert!(source.is_connection_refusal(), "{source}");
}

#[tokio::test]
async fn fails_to_open_when_no_sentinel_is_reachable() {
    let (_held, address) = crate::test_support::refusing();
    let sentinels = [address.to_string().parse().unwrap()];
    let target =
        RedisTarget::sentinel("ostrel-master", &sentinels, None, "redis://ignored", None).unwrap();
    let error = CommandPool::open(target, size(1), TIMEOUT)
        .await
        .err()
        .unwrap();

    let ConnectError::Unreachable { source } = &error else {
        panic!("expected Redis to be unreachable, got {error:?}");
    };
    assert!(source.is_connection_refusal(), "{source}");
}

#[tokio::test]
async fn re_establishes_a_connection_redis_dropped() {
    let redis = TestRedis::start().await;
    let pool = open(&redis, 1, TIMEOUT).await;
    kill_pool_connections(&redis).await;

    let on_the_dropped_connection = ping(&pool).await;
    let on_a_new_connection = ping(&pool).await;
    let Err(BackendError::Ambiguous { source }) = &on_the_dropped_connection else {
        panic!("expected an ambiguous failure, got {on_the_dropped_connection:?}");
    };
    assert!(
        source
            .downcast_ref::<redis::RedisError>()
            .unwrap()
            .is_connection_dropped(),
        "{source}"
    );
    assert_eq!(on_a_new_connection.unwrap(), "PONG");
}

#[tokio::test]
async fn a_connection_that_cannot_be_re_established_did_not_execute_the_command() {
    let redis = TestRedis::start().await;
    let pool = open(&redis, 1, TIMEOUT).await;
    redis.container.stop().await.unwrap();
    let _on_the_lost_connection = ping(&pool).await;
    let error = pool.connection().await.err().unwrap();

    let BackendError::NotExecuted { source } = &error else {
        panic!("expected a failure that proves nothing ran, got {error:?}");
    };
    assert!(
        source
            .downcast_ref::<redis::RedisError>()
            .unwrap()
            .is_connection_refusal(),
        "{source}"
    );
}

/// A relay between a pool and a Redis that, once muted, reads what the pool sends and forwards none of it, so
/// the peer is connected and never answers.
struct MutableRelay {
    address: std::net::SocketAddr,
    muted: Arc<AtomicBool>,
}

impl MutableRelay {
    fn to(redis: &TestRedis) -> Self {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let upstream = redis.url.trim_start_matches("redis://").to_owned();
        let muted = Arc::new(AtomicBool::new(false));
        let relayed = Arc::clone(&muted);
        std::thread::spawn(move || {
            let (mut client, _) = listener.accept().unwrap();
            let mut server = std::net::TcpStream::connect(upstream).unwrap();
            let mut replies = server.try_clone().unwrap();
            let mut to_client = client.try_clone().unwrap();
            std::thread::spawn(move || {
                let _until_either_side_closes = std::io::copy(&mut replies, &mut to_client);
            });
            let mut chunk = [0_u8; 4096];
            while let Ok(read) = client.read(&mut chunk) {
                if read == 0 {
                    break;
                }
                if !relayed.load(Ordering::SeqCst) {
                    server.write_all(&chunk[..read]).unwrap();
                }
            }
        });
        Self { address, muted }
    }

    fn mute(&self) {
        self.muted.store(true, Ordering::SeqCst);
    }
}

/// Time is paused once the pool is open, so the command timeout is crossed by the runtime idling on a peer that
/// never answers, and nothing else can end the command.
#[tokio::test]
async fn a_reply_that_never_comes_fails_as_a_timeout() {
    let redis = TestRedis::start().await;
    let relay = MutableRelay::to(&redis);
    let url = format!("redis://{}", relay.address);
    let pool = CommandPool::open(RedisTarget::standalone(&url).unwrap(), size(1), TIMEOUT)
        .await
        .unwrap();
    let mut connection = pool.connection().await.unwrap();
    assert_eq!(
        connection
            .query::<String>(&redis::cmd("PING"))
            .await
            .unwrap(),
        "PONG"
    );
    relay.mute();
    tokio::time::pause();
    let asked_at = tokio::time::Instant::now();

    let answered = tokio::time::timeout(
        TIMEOUT * 6,
        connection.query::<()>(redis::cmd("BLPOP").arg("never-pushed").arg(0)),
    )
    .await
    .expect("the command was neither answered nor given up on by its timeout");

    assert!(answered.unwrap_err().is_timeout());
    assert!(
        asked_at.elapsed() >= TIMEOUT,
        "the command was given up on before the pool's command timeout"
    );
}

#[tokio::test]
async fn spreads_commands_over_the_pool() {
    let redis = TestRedis::start().await;
    let pool = open(&redis, 2, TIMEOUT).await;

    let used = pool_client_ids(&pool, 2).await;

    assert_eq!(used.len(), 2, "{used:?}");
}

#[tokio::test]
async fn a_push_connection_hands_published_messages_to_its_sender_outside_the_pool() {
    let redis = TestRedis::start().await;
    let pool = open(&redis, 1, TIMEOUT).await;
    let (sender, mut received) = tokio::sync::mpsc::unbounded_channel();

    let mut connection = pool.push_connector().open(sender).await.unwrap();
    connection.subscribe("news").await.unwrap();
    redis::cmd("PUBLISH")
        .arg("news")
        .arg("hello")
        .query_async::<()>(&mut redis.admin().await)
        .await
        .unwrap();

    let message = loop {
        let push = tokio::time::timeout(FAILURE_BOUND, received.recv())
            .await
            .unwrap()
            .unwrap();
        if let Some(message) = redis::Msg::from_push_info(push) {
            break message;
        }
    };
    assert_eq!(message.get_channel_name(), "news");
    assert_eq!(message.get_payload_bytes(), b"hello");
    let pooled = pool_client_ids(&pool, 1).await;
    assert_eq!(pooled.len(), 1, "the pool keeps its own connection");
}
