use std::collections::BTreeSet;
use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_backend::BackendError;

use super::*;
use crate::error::ConnectError;
use crate::settings::RedisTarget;
use crate::test_support::{MutableRelay, TestRedis};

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

/// The keepalive timer is armed on a socket the kernel keeps `SO_KEEPALIVE` set on while it is idle, with the
/// idle time the adapter asks for.
#[cfg(target_os = "linux")]
mod keepalive {
    use std::time::Duration;

    const KEEPALIVE_TIMER: &str = "02";

    const ESTABLISHED: &str = "01";

    /// The idle time before the first probe, as the guide for operators names it, written out here so that a
    /// change of the adapter's constant fails the test that reads the kernel's timer.
    const IDLE: Duration = Duration::from_secs(30);

    /// What a socket's timer must still have left a moment after the socket was set: the idle time less the few
    /// seconds the commands of a test could take, which are milliseconds.
    const LEFT_AT_LEAST: Duration = Duration::from_secs(25);

    /// What the kernel lists of a socket's timer: its kind, and the time left on it (`/proc/net/tcp` writes it in
    /// hundredths of a second).
    pub(super) struct Timer {
        kind: String,
        left: Duration,
    }

    impl Timer {
        /// Whether the timer is the keepalive's, armed for the idle time the adapter asks for: at most the idle
        /// time, never more, and not much less a moment after the socket was set.
        pub(super) fn is_keepalive_armed_for_the_idle_time(&self) -> bool {
            self.kind == KEEPALIVE_TIMER && self.left <= IDLE && self.left > LEFT_AT_LEAST
        }
    }

    impl std::fmt::Debug for Timer {
        fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(formatter, "timer {} with {:?} left", self.kind, self.left)
        }
    }

    /// The timers of this process's established sockets to `port`, as the kernel lists them: one entry per socket.
    pub(super) fn timers_of_sockets_to(port: u16) -> Vec<Timer> {
        let remote_port = format!(":{port:04X}");
        ["/proc/net/tcp", "/proc/net/tcp6"]
            .iter()
            .filter_map(|table| std::fs::read_to_string(table).ok())
            .flat_map(|table| {
                table
                    .lines()
                    .skip(1)
                    .filter_map(|line| {
                        let fields: Vec<&str> = line.split_whitespace().collect();
                        let remote = fields.get(2)?;
                        let (kind, left) = fields.get(5)?.split_once(':')?;
                        let hundredths = u64::from_str_radix(left, 16).ok()?;
                        (remote.ends_with(&remote_port) && fields.get(3) == Some(&ESTABLISHED))
                            .then(|| Timer {
                                kind: kind.to_owned(),
                                left: Duration::from_millis(hundredths * 10),
                            })
                    })
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// Reads the sockets to `port` until there are `sockets` of them: a connection the server closed is closed
    /// here by the task that drives it, which a read straight after the close can still find open. Fails at
    /// `bound`, saying what it last saw.
    pub(super) async fn timers_of_exactly(
        port: u16,
        sockets: usize,
        bound: Duration,
    ) -> Vec<Timer> {
        let deadline = tokio::time::Instant::now() + bound;
        loop {
            let timers = timers_of_sockets_to(port);
            if timers.len() == sockets {
                return timers;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the sockets to the server never numbered {sockets}: {timers:?}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

#[cfg(target_os = "linux")]
fn port_of(redis: &TestRedis) -> u16 {
    redis.url.rsplit(':').next().unwrap().parse().unwrap()
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn every_command_connection_has_tcp_keepalive_set_on_its_socket_for_the_idle_time_asked() {
    let redis = TestRedis::start().await;
    let pool = open(&redis, 3, TIMEOUT).await;
    ping(&pool).await.unwrap();

    let timers = keepalive::timers_of_sockets_to(port_of(&redis));

    assert_eq!(timers.len(), 3, "{timers:?}");
    assert!(
        timers
            .iter()
            .all(keepalive::Timer::is_keepalive_armed_for_the_idle_time),
        "{timers:?}"
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_pub_sub_connection_has_tcp_keepalive_set_on_its_socket_for_the_idle_time_asked() {
    let redis = TestRedis::start().await;
    let pool = open(&redis, 1, TIMEOUT).await;
    let (sender, _pushes) = tokio::sync::mpsc::unbounded_channel();
    let _push_connection = pool.push_connector().open(sender).await.unwrap();

    let timers = keepalive::timers_of_sockets_to(port_of(&redis));

    assert_eq!(timers.len(), 2, "{timers:?}");
    assert!(
        timers
            .iter()
            .all(keepalive::Timer::is_keepalive_armed_for_the_idle_time),
        "{timers:?}"
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_replacement_connection_has_tcp_keepalive_set_on_its_socket_for_the_idle_time_asked() {
    let redis = TestRedis::start().await;
    let pool = open(&redis, 1, TIMEOUT).await;
    kill_pool_connections(&redis).await;
    assert!(ping(&pool).await.is_err(), "the killed connection answers");
    ping(&pool).await.unwrap();

    let timers = keepalive::timers_of_exactly(port_of(&redis), 1, FAILURE_BOUND).await;

    assert!(
        timers
            .iter()
            .all(keepalive::Timer::is_keepalive_armed_for_the_idle_time),
        "{timers:?}"
    );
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
            .downcast_ref::<RedisError>()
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
            .downcast_ref::<RedisError>()
            .unwrap()
            .is_connection_refusal(),
        "{source}"
    );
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

async fn marker_through(pool: &CommandPool) -> Result<String, RedisError> {
    let mut connection = pool.connection().await.unwrap();
    connection.query(redis::cmd("GET").arg("marker")).await
}

async fn mark(redis: &TestRedis, value: &str) {
    redis::cmd("SET")
        .arg("marker")
        .arg(value)
        .query_async::<()>(&mut redis.admin().await)
        .await
        .unwrap();
}

/// The peer goes silent without closing anything, then the address moves to another Redis: the pool must not
/// keep the connection the timed-out command ran on. Time is paused only while the command waits for its timeout;
/// connecting runs in real time.
#[tokio::test]
async fn a_connection_whose_command_timed_out_is_replaced_and_reaches_the_moved_address() {
    let (old, new) = (TestRedis::start().await, TestRedis::start().await);
    mark(&old, "old").await;
    mark(&new, "new").await;
    let relay = MutableRelay::to(&old);
    let url = format!("redis://{}", relay.address);
    let pool = CommandPool::open(RedisTarget::standalone(&url).unwrap(), size(1), TIMEOUT)
        .await
        .unwrap();
    assert_eq!(marker_through(&pool).await.unwrap(), "old");
    relay.mute();
    relay.point_at(&new);
    tokio::time::pause();

    let timed_out = tokio::time::timeout(TIMEOUT * 6, marker_through(&pool))
        .await
        .expect("the command was neither answered nor given up on by its timeout");
    tokio::time::resume();

    assert!(timed_out.unwrap_err().is_timeout());
    let next = tokio::time::timeout(FAILURE_BOUND, marker_through(&pool))
        .await
        .expect("the command after the timeout kept waiting on the silent connection");
    assert_eq!(next.unwrap(), "new");
}

#[tokio::test]
async fn a_connection_whose_command_the_server_refused_is_kept() {
    let redis = TestRedis::start().await;
    let pool = open(&redis, 1, TIMEOUT).await;
    let before = pool_client_ids(&pool, 1).await;
    redis::cmd("SET")
        .arg("text")
        .arg("x")
        .query_async::<()>(&mut redis.admin().await)
        .await
        .unwrap();
    let mut connection = pool.connection().await.unwrap();

    let refused = connection
        .query::<()>(redis::cmd("LPUSH").arg("text").arg("y"))
        .await
        .unwrap_err();

    assert_eq!(refused.code(), Some("WRONGTYPE"), "{refused}");
    assert_eq!(pool_client_ids(&pool, 1).await, before);
}

/// The failure of a command that ran on a connection the pool already replaced says nothing about the new one.
#[tokio::test]
async fn a_late_failure_on_a_replaced_connection_leaves_its_successor() {
    let redis = TestRedis::start().await;
    let pool = open(&redis, 1, TIMEOUT).await;
    let first_ids = pool_client_ids(&pool, 1).await;
    let (first, late) = (
        pool.connection().await.unwrap(),
        pool.connection().await.unwrap(),
    );
    pool.discard(first.slot, first.generation).await;
    let successor_ids = pool_client_ids(&pool, 1).await;

    pool.discard(late.slot, late.generation).await;

    assert_ne!(successor_ids, first_ids);
    assert_eq!(pool_client_ids(&pool, 1).await, successor_ids);
}

/// What a lent connection does with the timeout of a command depends on which connection the command ran on, not
/// on which one the slot holds by then: the connection lent before the slot was replaced is discarded as it was.
#[tokio::test]
async fn a_command_that_times_out_through_a_connection_lent_before_the_slot_was_replaced_leaves_its_successor()
 {
    let (old, new) = (TestRedis::start().await, TestRedis::start().await);
    let relay = MutableRelay::to(&old);
    let url = format!("redis://{}", relay.address);
    let pool = CommandPool::open(RedisTarget::standalone(&url).unwrap(), size(1), TIMEOUT)
        .await
        .unwrap();
    let (mut early, mut late) = (
        pool.connection().await.unwrap(),
        pool.connection().await.unwrap(),
    );
    relay.mute();
    relay.point_at(&new);
    late.answer_within(SHORT);
    tokio::time::pause();
    let first = tokio::time::timeout(FAILURE_BOUND, late.query::<String>(&redis::cmd("PING")))
        .await
        .expect("the command was neither answered nor given up on by its timeout");
    tokio::time::resume();
    assert!(first.unwrap_err().is_timeout());
    let successor_ids = pool_client_ids(&pool, 1).await;
    early.answer_within(SHORT);
    tokio::time::pause();

    let second = tokio::time::timeout(FAILURE_BOUND, early.query::<String>(&redis::cmd("PING")))
        .await
        .expect("the command was neither answered nor given up on by its timeout");
    tokio::time::resume();

    assert!(second.unwrap_err().is_timeout());
    assert_eq!(
        pool_client_ids(&pool, 1).await,
        successor_ids,
        "the connection that replaced the one the command ran on is kept"
    );
}

/// A Sentinel that accepts every connection and never answers, so a resolve through it waits for its own bounds.
struct SilentSentinel {
    address: std::net::SocketAddr,
    accepted: tokio::sync::watch::Receiver<usize>,
}

impl SilentSentinel {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (count, accepted) = tokio::sync::watch::channel(0);
        tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((stream, _)) = listener.accept().await {
                held.push(stream);
                count.send_replace(held.len());
            }
        });
        Self { address, accepted }
    }

    async fn until_accepted(&self, connections: usize) {
        let mut accepted = self.accepted.clone();
        tokio::time::timeout(
            FAILURE_BOUND,
            accepted.wait_for(|accepted| *accepted >= connections),
        )
        .await
        .expect("the Sentinel was never connected to")
        .expect("the Sentinel stays up");
    }
}

/// How long the pool in these tests waits for the reply of a command, and so for a connection.
const SHORT: Duration = Duration::from_millis(100);

/// A pool whose every slot is empty, behind a Sentinel that never answers: the state after command timeouts
/// discarded every connection.
fn pool_behind(sentinel: &SilentSentinel, slots: usize) -> CommandPool {
    let sentinels = [sentinel.address.to_string().parse().unwrap()];
    let target =
        RedisTarget::sentinel("ostrel-master", &sentinels, None, "redis://ignored", None).unwrap();
    CommandPool {
        connector: Arc::new(Connector::new(target, SHORT).unwrap()),
        timeout: SHORT,
        slots: (0..slots).map(|_| Mutex::new(Slot::default())).collect(),
        next: AtomicUsize::new(0),
    }
}

/// What a caller of the pool got, and how long it waited for it on the paused clock.
async fn connection_outcome(pool: &CommandPool) -> (Result<(), BackendError>, Duration) {
    let started = tokio::time::Instant::now();
    let connection = pool.connection().await.map(|_connection| ());
    (connection, started.elapsed())
}

/// The paused clock ends a wait on its next millisecond, so a wait of the command timeout reads at most one more;
/// the Sentinel's own bounds, which the command timeout must come before, are a response timeout of 500 ms and a
/// connect timeout of 1 s.
fn given_up_at_the_command_timeout(waited: Duration) {
    assert!(
        (SHORT..=SHORT + Duration::from_millis(1)).contains(&waited),
        "the connect was given up after {waited:?}, not at the command timeout {SHORT:?}"
    );
}

fn a_connect_that_timed_out(outcome: &(Result<(), BackendError>, Duration)) {
    let (result, waited) = outcome;
    let Err(BackendError::NotExecuted { source }) = result else {
        panic!("a connection that was never made did not execute the command, not {result:?}");
    };
    let timed_out = source
        .downcast_ref::<RedisError>()
        .is_some_and(RedisError::is_timeout);
    assert!(timed_out, "{source}");
    given_up_at_the_command_timeout(*waited);
}

#[tokio::test]
async fn a_reconnect_through_a_sentinel_that_never_answers_is_given_up_at_the_command_timeout_as_not_executed()
 {
    let sentinel = SilentSentinel::start().await;
    let pool = pool_behind(&sentinel, 1);
    tokio::time::pause();

    let outcome = connection_outcome(&pool).await;
    tokio::time::resume();

    a_connect_that_timed_out(&outcome);
    sentinel.until_accepted(1).await;
}

#[tokio::test]
async fn reconnects_of_two_slots_behind_one_sentinel_are_each_given_up_at_the_command_timeout() {
    let sentinel = SilentSentinel::start().await;
    let pool = pool_behind(&sentinel, 2);
    tokio::time::pause();

    let (first, second) = tokio::join!(connection_outcome(&pool), connection_outcome(&pool));
    tokio::time::resume();

    a_connect_that_timed_out(&first);
    a_connect_that_timed_out(&second);
    sentinel.until_accepted(1).await;
}

#[tokio::test]
async fn a_caller_waiting_for_a_slot_that_is_reconnecting_gives_up_at_the_command_timeout_too() {
    let sentinel = SilentSentinel::start().await;
    let pool = pool_behind(&sentinel, 1);
    tokio::time::pause();

    let (first, second) = tokio::join!(connection_outcome(&pool), connection_outcome(&pool));
    tokio::time::resume();

    a_connect_that_timed_out(&first);
    a_connect_that_timed_out(&second);
    sentinel.until_accepted(1).await;
}

#[tokio::test]
async fn a_pub_sub_connection_opened_through_a_sentinel_that_never_answers_is_given_up_at_the_command_timeout()
 {
    let sentinel = SilentSentinel::start().await;
    let pool = pool_behind(&sentinel, 1);
    let (sender, _received) = tokio::sync::mpsc::unbounded_channel();
    tokio::time::pause();

    let started = tokio::time::Instant::now();
    let opened = pool.push_connector().open(sender).await;
    let waited = started.elapsed();
    tokio::time::resume();

    let error = opened.expect_err("the Sentinel never answers");
    assert!(error.is_timeout(), "{error}");
    given_up_at_the_command_timeout(waited);
    sentinel.until_accepted(1).await;
}
