use std::cell::Cell;
use std::ffi::OsString;
use std::io;
use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_backend::{Clock, ManualClock};
use ostrel_config::{BackendConfig, BackendKind, ClusterConfig, SecretSource};
use ostrel_values::Ts;

use super::*;

fn memory() -> BackendConfig {
    BackendConfig {
        kind: BackendKind::Memory,
        redis: None,
        postgres: None,
    }
}

/// A node whose Redis URL is a reference, so a test decides what it reads.
fn redis() -> BackendConfig {
    ClusterConfig::from_yaml(
        "\
cluster:
  name: test-cluster
backend:
  kind: redis
  redis:
    url_env: OSTREL_REDIS_URL
    command_timeout: 100ms
listeners:
  - name: internal
    kind: grpc
    bind: 127.0.0.1:7700
",
    )
    .expect("the fixture's config parses")
    .backend
}

fn redis_config() -> RedisConfig {
    redis().redis.expect("the fixture configures redis")
}

/// The config key the fixture's Redis URL is read from.
const URL_VAR: &str = "OSTREL_REDIS_URL";

/// Reads nothing at all: no variable is set and no file can be read.
const NOTHING: SecretSource<'static> = SecretSource {
    env_var: &|_| None,
    read_file: &|_| Err(io::Error::other("no secret files in these tests")),
};

/// A Redis reached without TLS, at a host that never resolves: only its settings are read.
const PLAIN_URL: SecretSource<'static> = SecretSource {
    env_var: &|name| match name {
        URL_VAR => Some(OsString::from("redis://redis.invalid:6379/")),
        _ => None,
    },
    read_file: &|_| Err(io::Error::other("no secret files in these tests")),
};

/// The same Redis, reached over TLS.
const TLS_URL: SecretSource<'static> = SecretSource {
    env_var: &|name| match name {
        URL_VAR => Some(OsString::from("rediss://redis.invalid:6379/")),
        _ => None,
    },
    read_file: &|_| Err(io::Error::other("no secret files in these tests")),
};

#[tokio::test]
async fn the_in_memory_backend_is_opened_at_the_layout_this_node_requires() {
    let opened = open(&memory(), &NOTHING)
        .await
        .expect("the in-memory backend opens");

    assert_eq!(opened.kind, BackendKind::Memory);
    assert_eq!(
        opened
            .backend
            .layout_version()
            .await
            .expect("the layout reads"),
        Some(LAYOUT_VERSION),
        "its layout lives in this process, so opening it writes the layout"
    );
}

#[tokio::test]
async fn a_redis_whose_url_cannot_be_read_is_refused_before_a_connection_is_tried() {
    let error = open(&redis(), &NOTHING)
        .await
        .err()
        .expect("the url cannot be read");

    assert_eq!(
        error.to_string(),
        "the backend settings are unusable: cannot read backend.redis.url"
    );
}

#[tokio::test]
async fn a_redis_nothing_listens_on_cannot_be_reached() {
    let (_held, address) = crate::test_support::refusing();
    let url = format!("redis://{address}/");
    let secrets = SecretSource {
        env_var: &|name| (name == URL_VAR).then(|| OsString::from(url.clone())),
        read_file: &|_| Err(io::Error::other("no secret files in these tests")),
    };

    let error = open(&redis(), &secrets)
        .await
        .err()
        .expect("nothing listens there");

    assert!(
        error
            .to_string()
            .starts_with("the backend cannot be reached: cannot connect to Redis: "),
        "{error}"
    );
}

/// The error a connection to a Redis nothing listens on fails with.
async fn refused() -> BackendOpenError {
    let (_held, address) = crate::test_support::refusing();
    let url = format!("redis://{address}/");
    let secrets = SecretSource {
        env_var: &|name| (name == URL_VAR).then(|| OsString::from(url.clone())),
        read_file: &|_| Err(io::Error::other("no secret files in these tests")),
    };
    open(&redis(), &secrets)
        .await
        .err()
        .expect("nothing listens there")
}

/// `count` refusals, obtained before a test pauses time so that no timer races the refusal.
async fn refusals(count: usize) -> std::cell::RefCell<Vec<BackendOpenError>> {
    let mut all = Vec::new();
    for _ in 0..count {
        all.push(refused().await);
    }
    std::cell::RefCell::new(all)
}

/// Paused time rounds each sleep up to a millisecond, so the waits are read to the nearest second.
fn assert_waited(since: tokio::time::Instant, seconds: u64) {
    let waited = since.elapsed();
    assert!(
        waited >= Duration::from_secs(seconds) && waited < Duration::from_secs(seconds + 1),
        "waited {waited:?}, not {seconds}s"
    );
}

fn retry_of(attempts: u32) -> ConnectRetry {
    ConnectRetry {
        attempts: NonZeroU32::new(attempts).expect("a test asks for an attempt"),
        first_wait: Duration::from_secs(2),
    }
}

#[tokio::test]
async fn a_refused_connection_names_the_cause_the_redis_client_gave() {
    let error = refused().await;

    let message = error.to_string();
    assert!(
        message.starts_with("the backend cannot be reached: cannot connect to Redis: "),
        "{message}"
    );
    assert!(message.len() > "the backend cannot be reached: cannot connect to Redis: ".len());
}

#[tokio::test]
async fn a_connection_that_fails_twice_and_then_succeeds_is_retried_with_doubling_waits() {
    let failures = refusals(2).await;
    tokio::time::pause();
    let attempts = Cell::new(0_u32);
    let started = tokio::time::Instant::now();

    let outcome = retrying(retry_of(5), || async {
        attempts.set(attempts.get() + 1);
        if attempts.get() < 3 {
            Err(failures.borrow_mut().remove(0))
        } else {
            Ok("connected")
        }
    })
    .await;

    assert_eq!(outcome.expect("the third attempt connects"), "connected");
    assert_eq!(attempts.get(), 3);
    assert_waited(started, 2 + 4);
}

#[tokio::test]
async fn a_connection_that_never_succeeds_fails_after_the_bound_with_the_cause() {
    let failures = refusals(4).await;
    tokio::time::pause();
    let attempts = Cell::new(0_u32);
    let started = tokio::time::Instant::now();

    let outcome: Result<(), _> = retrying(retry_of(4), || async {
        attempts.set(attempts.get() + 1);
        Err(failures.borrow_mut().remove(0))
    })
    .await;

    let message = outcome.expect_err("no attempt connects").to_string();
    assert_eq!(attempts.get(), 4);
    assert_waited(started, 2 + 4 + 8);
    assert!(
        message.starts_with("the backend cannot be reached: cannot connect to Redis: "),
        "{message}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_failure_that_waiting_cannot_cure_is_not_retried() {
    let attempts = Cell::new(0_u32);
    let started = tokio::time::Instant::now();

    let outcome: Result<(), _> = retrying(retry_of(5), || async {
        attempts.set(attempts.get() + 1);
        Err(BackendOpenError::SectionMissing {
            kind: BackendKind::Redis,
        })
    })
    .await;

    assert!(matches!(
        outcome,
        Err(BackendOpenError::SectionMissing { .. })
    ));
    assert_eq!(attempts.get(), 1);
    assert_eq!(started.elapsed(), Duration::ZERO);
}

#[test]
fn a_redis_without_tls_is_set_up_with_the_warning_that_says_so() {
    let (_settings, warning) = redis_settings(&redis_config(), &PLAIN_URL).expect("the url reads");

    assert_eq!(
        warning,
        Some("Redis connections are not encrypted; enable backend.redis.tls")
    );
}

#[test]
fn a_redis_over_tls_is_set_up_without_a_warning() {
    let (_settings, warning) = redis_settings(&redis_config(), &TLS_URL).expect("the url reads");

    assert_eq!(warning, None);
}

#[tokio::test]
async fn migrating_leaves_the_backend_at_the_layout_this_node_requires() {
    let opened = open(&memory(), &NOTHING)
        .await
        .expect("the in-memory backend opens");

    assert_eq!(
        migrate(opened.backend.as_ref())
            .await
            .expect("the layout is written"),
        LAYOUT_VERSION
    );
}

#[tokio::test]
async fn migrating_twice_migrates_once() {
    let opened = open(&memory(), &NOTHING)
        .await
        .expect("the in-memory backend opens");

    let first = migrate(opened.backend.as_ref())
        .await
        .expect("the layout is written");
    let again = migrate(opened.backend.as_ref())
        .await
        .expect("the layout is written again");

    assert_eq!(first, LAYOUT_VERSION);
    assert_eq!(again, first);
}

#[tokio::test]
async fn a_redis_backend_without_its_own_section_is_refused() {
    let without = BackendConfig {
        kind: BackendKind::Redis,
        redis: None,
        postgres: None,
    };

    let error = open(&without, &NOTHING)
        .await
        .err()
        .expect("there are no settings to connect with");

    assert_eq!(
        error.to_string(),
        "`backend.kind` is redis but the `backend.redis` section is missing"
    );
}

#[tokio::test]
async fn a_memory_backend_opened_on_a_clock_reads_backend_time_from_it() {
    let start = Ts::try_from(1_700_000_000_000_000_i64).expect("the start is a backend time");
    let clock = Arc::new(ManualClock::new(start));

    let opened = open_on(
        &memory(),
        &NOTHING,
        Arc::clone(&clock) as Arc<dyn Clock>,
        Retention::default(),
    )
    .await
    .expect("a memory backend opens");

    assert_eq!(
        opened.backend.now().await.expect("it tells the time"),
        start
    );
    clock
        .advance(Duration::from_secs(90))
        .expect("the clock moves forward");
    assert_eq!(
        opened.backend.now().await.expect("it tells the time"),
        Ts::try_from(1_700_000_090_000_000_i64).expect("a backend time")
    );
}

fn postgres() -> BackendConfig {
    ClusterConfig::from_yaml(
        "\
cluster:
  name: test-cluster
backend:
  kind: postgres
  postgres:
    url_env: OSTREL_POSTGRES_URL
listeners:
  - name: internal
    kind: grpc
    bind: 127.0.0.1:7700
",
    )
    .expect("the fixture's config parses")
    .backend
}

#[tokio::test]
async fn a_postgres_backend_without_its_own_section_is_refused() {
    let without = BackendConfig {
        kind: BackendKind::Postgres,
        redis: None,
        postgres: None,
    };

    let error = open(&without, &NOTHING)
        .await
        .err()
        .expect("there are no settings to connect with");

    assert_eq!(
        error.to_string(),
        "`backend.kind` is postgres but the `backend.postgres` section is missing"
    );
}

#[tokio::test]
async fn a_postgres_backend_is_not_opened_by_this_build_yet() {
    let error = open(&postgres(), &NOTHING)
        .await
        .err()
        .expect("no adapter is wired into the node yet");

    assert_eq!(
        error.to_string(),
        "`backend.kind` is postgres, which a node cannot open yet"
    );
}
