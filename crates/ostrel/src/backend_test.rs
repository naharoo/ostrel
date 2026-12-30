use std::cell::Cell;
use std::ffi::OsString;
use std::io;
use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_backend::{Clock, ManualClock};
use ostrel_backend_postgres::{CertificateProblem, ConnectError as PostgresConnectError};
use ostrel_config::{
    BackendConfig, BackendKind, ClusterConfig, PostgresConfig, RedisEndpoint, SecretRef,
    SecretSource,
};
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
        None,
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

const POSTGRES_URL_VAR: &str = "OSTREL_POSTGRES_URL";

fn postgres_config() -> PostgresConfig {
    postgres()
        .postgres
        .expect("the fixture configures postgres")
}

/// A node whose Postgres URL is `url`.
fn postgres_at(url: String) -> impl Fn(&str) -> Option<OsString> {
    move |name| (name == POSTGRES_URL_VAR).then(|| OsString::from(url.clone()))
}

#[tokio::test]
async fn a_postgres_whose_url_cannot_be_read_is_refused_before_a_connection_is_tried() {
    let error = open(&postgres(), &NOTHING)
        .await
        .err()
        .expect("the url cannot be read");

    assert_eq!(
        error.to_string(),
        "the backend settings are unusable: cannot read backend.postgres.url"
    );
}

#[tokio::test]
async fn a_postgres_url_of_another_scheme_is_refused_before_a_connection_is_tried() {
    let at = postgres_at("redis://redis.invalid:6379/".to_owned());
    let secrets = SecretSource {
        env_var: &at,
        read_file: &|_| Err(io::Error::other("no secret files in these tests")),
    };

    let error = open(&postgres(), &secrets)
        .await
        .err()
        .expect("the scheme is not Postgres");

    assert_eq!(
        error.to_string(),
        "the backend settings are unusable: backend.postgres.url must be a postgres:// or postgresql:// URL"
    );
}

/// The error a connection to a Postgres nothing listens on fails with.
async fn refused_by_postgres() -> BackendOpenError {
    let (_held, address) = crate::test_support::refusing();
    let at = postgres_at(format!("postgres://ostrel:secret@{address}/ostrel"));
    let secrets = SecretSource {
        env_var: &at,
        read_file: &|_| Err(io::Error::other("no secret files in these tests")),
    };
    open(&postgres(), &secrets)
        .await
        .err()
        .expect("nothing listens there")
}

const POSTGRES_UNREACHABLE: &str = "the backend cannot be reached: cannot connect to Postgres: ";

#[tokio::test]
async fn a_postgres_nothing_listens_on_cannot_be_reached() {
    let message = refused_by_postgres().await.to_string();

    assert!(message.starts_with(POSTGRES_UNREACHABLE), "{message}");
    assert!(message.len() > POSTGRES_UNREACHABLE.len(), "{message}");
}

#[tokio::test]
async fn a_postgres_that_cannot_be_reached_is_attempted_again_with_doubling_waits() {
    let first = refused_by_postgres().await;
    let second = refused_by_postgres().await;
    let failures = std::cell::RefCell::new(vec![first, second]);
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

#[tokio::test(start_paused = true)]
async fn a_postgres_that_refuses_the_node_is_not_attempted_again() {
    let attempts = Cell::new(0_u32);
    let started = tokio::time::Instant::now();

    let outcome: Result<(), _> = retrying(retry_of(5), || async {
        attempts.set(attempts.get() + 1);
        Err(BackendOpenError::PostgresUnreachable(
            ostrel_backend_postgres::ConnectError::ServerTooOld {
                found: "14.1".to_owned(),
                required: 15,
            },
        ))
    })
    .await;

    assert_eq!(
        outcome.expect_err("no attempt connects").to_string(),
        "the backend cannot be reached: Postgres 14.1 is older than the Postgres 15 this node needs"
    );
    assert_eq!(attempts.get(), 1);
    assert_eq!(started.elapsed(), Duration::ZERO);
}

/// `count` refusals of a Postgres, obtained before a test pauses time so that no timer races the refusal.
async fn postgres_refusals(count: usize) -> std::cell::RefCell<Vec<BackendOpenError>> {
    let mut all = Vec::new();
    for _ in 0..count {
        all.push(refused_by_postgres().await);
    }
    std::cell::RefCell::new(all)
}

#[tokio::test]
async fn the_retry_allowed_a_first_connection_is_five_attempts_over_thirty_seconds() {
    let failures = postgres_refusals(5).await;
    tokio::time::pause();
    let attempts = Cell::new(0_u32);
    let started = tokio::time::Instant::now();

    let outcome: Result<(), _> = retrying(ConnectRetry::FIRST_CONNECTION, || async {
        attempts.set(attempts.get() + 1);
        Err(failures.borrow_mut().remove(0))
    })
    .await;

    let error = outcome.expect_err("no attempt connects");
    assert!(
        error.to_string().starts_with(POSTGRES_UNREACHABLE),
        "{error}"
    );
    assert_eq!(attempts.get(), 5);
    assert_waited(started, 2 + 4 + 8 + 16);
}

#[tokio::test]
async fn opening_for_a_migration_attempts_an_unreachable_postgres_as_often_as_the_retry_allows() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("the test's own port");
    let at = postgres_at(format!(
        "postgres://ostrel:secret@{}/ostrel",
        listener.local_addr().expect("the test's own address")
    ));
    let secrets = SecretSource {
        env_var: &at,
        read_file: &|_| Err(io::Error::other("no secret files in these tests")),
    };
    let attempts = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let counting = tokio::spawn({
        let attempts = Arc::clone(&attempts);
        async move {
            while let Ok((connection, _from)) = listener.accept().await {
                attempts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                drop(connection);
            }
        }
    });

    let outcome = open_for_migration(&postgres(), &secrets, retry_in_milliseconds(3)).await;

    counting.abort();
    let error = outcome
        .err()
        .expect("a server that hangs up is never reached");
    assert!(
        error.to_string().starts_with(POSTGRES_UNREACHABLE),
        "{error}"
    );
    assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 3);
}

fn retry_in_milliseconds(attempts: u32) -> ConnectRetry {
    ConnectRetry {
        attempts: NonZeroU32::new(attempts).expect("a test asks for an attempt"),
        first_wait: Duration::from_millis(1),
    }
}

/// A refusal for a failed TLS handshake and one for a rejected certificate, built on the errors the driver gives
/// when nothing listens, which are taken before time is paused.
async fn tls_refusals() -> [PostgresConnectError; 2] {
    let mut sources = Vec::new();
    for _ in 0..2 {
        let BackendOpenError::PostgresUnreachable(PostgresConnectError::Unreachable { source }) =
            refused_by_postgres().await
        else {
            panic!("a refused connection is unreachable");
        };
        sources.push(source);
    }
    let (Some(second), Some(first)) = (sources.pop(), sources.pop()) else {
        panic!("two refusals were taken");
    };
    [
        PostgresConnectError::TlsHandshakeFailed { source: first },
        PostgresConnectError::ServerCertificateRejected {
            problem: CertificateProblem::UnknownIssuer,
            source: second,
        },
    ]
}

#[tokio::test]
async fn a_postgres_that_refuses_the_node_in_any_other_way_is_not_attempted_again() {
    let [tls_failed, certificate_rejected] = tls_refusals().await;
    tokio::time::pause();
    let refusals = [
        tls_failed,
        certificate_rejected,
        PostgresConnectError::NoticeNotReceived {
            within: Duration::from_secs(5),
        },
        PostgresConnectError::ListenUnanswered {
            within: Duration::from_secs(5),
        },
        PostgresConnectError::CommandUnanswered {
            within: Duration::from_secs(5),
        },
    ];

    for refusal in refusals {
        let expected = format!("the backend cannot be reached: {refusal}");
        let refusal = std::cell::RefCell::new(Some(refusal));
        let attempts = Cell::new(0_u32);
        let started = tokio::time::Instant::now();

        let outcome: Result<(), _> = retrying(retry_of(5), || async {
            attempts.set(attempts.get() + 1);
            Err(BackendOpenError::PostgresUnreachable(
                refusal.borrow_mut().take().expect("attempted once"),
            ))
        })
        .await;

        assert_eq!(
            outcome.expect_err("no attempt connects").to_string(),
            expected
        );
        assert_eq!(attempts.get(), 1, "{expected}");
        assert_eq!(started.elapsed(), Duration::ZERO, "{expected}");
    }
}

#[test]
fn a_postgres_is_set_up_keeping_what_the_node_retains() {
    let retention = Retention {
        audit: Duration::from_hours(3),
        revisions: NonZeroU32::new(2).expect("two is not zero"),
        revision_age: Duration::from_hours(5),
    };
    let at = postgres_at("postgres://ostrel:secret@db.invalid:5432/ostrel".to_owned());
    let secrets = SecretSource {
        env_var: &at,
        read_file: &|_| Err(io::Error::other("no secret files in these tests")),
    };

    let (settings, _warning) =
        postgres_settings_keeping(&postgres_config(), &secrets, retention).expect("the url reads");

    assert!(
        format!("{settings:?}").contains(&format!("retention: {retention:?}")),
        "{settings:?}"
    );
}

#[test]
fn a_postgres_without_tls_is_set_up_with_the_warning_that_says_so() {
    let at = postgres_at("postgres://ostrel:secret@db.invalid:5432/ostrel".to_owned());
    let secrets = SecretSource {
        env_var: &at,
        read_file: &|_| Err(io::Error::other("no secret files in these tests")),
    };

    let (_settings, warning) =
        postgres_settings(&postgres_config(), &secrets).expect("the url reads");

    assert_eq!(
        warning,
        Some("Postgres connections are not encrypted; enable backend.postgres.tls")
    );
}

const POSTGRES_LISTEN_URL_VAR: &str = "OSTREL_POSTGRES_LISTEN_URL";

/// The warning for a node whose commands go to `url` and whose listen connections go to `listen_url`, when it has
/// one.
fn warning_of(url: &str, listen_url: Option<&str>) -> Option<&'static str> {
    let mut config = postgres_config();
    config.notifications.url =
        listen_url.map(|_| SecretRef::Env(POSTGRES_LISTEN_URL_VAR.to_owned()));
    let at = |name: &str| match name {
        POSTGRES_URL_VAR => Some(OsString::from(url)),
        POSTGRES_LISTEN_URL_VAR => listen_url.map(OsString::from),
        _ => None,
    };
    let secrets = SecretSource {
        env_var: &at,
        read_file: &|_| Err(io::Error::other("no secret files in these tests")),
    };

    postgres_settings(&config, &secrets)
        .expect("the urls read")
        .1
}

const SECURED: &str = "postgres://ostrel:secret@db.invalid:5432/ostrel?sslmode=require";
const PLAINTEXT_LISTEN: &str = "postgres://ostrel:secret@direct.invalid:5432/ostrel";
const SECURED_LISTEN: &str =
    "postgres://ostrel:secret@direct.invalid:5432/ostrel?sslmode=verify-full";

#[test]
fn a_secured_postgres_with_listen_connections_that_are_not_is_set_up_with_the_warning_that_names_them()
 {
    assert_eq!(
        warning_of(SECURED, Some(PLAINTEXT_LISTEN)),
        Some(
            "Postgres listen connections are not encrypted; add sslmode=require to \
             backend.postgres.notifications.url, or enable backend.postgres.tls"
        )
    );
}

#[test]
fn a_postgres_whose_commands_and_listen_connections_are_secured_is_set_up_without_a_warning() {
    assert_eq!(warning_of(SECURED, Some(SECURED_LISTEN)), None);
    assert_eq!(warning_of(SECURED, None), None);
}

#[test]
fn a_postgres_whose_commands_are_not_secured_is_warned_of_whatever_its_listen_connections_do() {
    let plaintext = "postgres://ostrel:secret@db.invalid:5432/ostrel";
    let warning = Some("Postgres connections are not encrypted; enable backend.postgres.tls");

    assert_eq!(warning_of(plaintext, Some(PLAINTEXT_LISTEN)), warning);
    assert_eq!(warning_of(plaintext, Some(SECURED_LISTEN)), warning);
}

#[derive(Clone, Copy)]
enum Opening {
    Serving,
    Migrating,
}

const PLAINTEXT_WARNING: &str =
    "Postgres connections are not encrypted; enable backend.postgres.tls";
const LISTEN_WARNING: &str = "Postgres listen connections are not encrypted";

/// What opening a Postgres whose commands go to `main_query` of an address that refuses every connection, and
/// whose listen connections go to `listen_url` when it has one, logs before the connection is refused.
async fn logged_opening(opening: Opening, main_query: &str, listen_url: Option<&str>) -> String {
    let (_held, address) = crate::test_support::refusing();
    let url = format!("postgres://ostrel:secret@{address}/ostrel{main_query}");
    let mut config = postgres();
    if let Some(postgres) = config.postgres.as_mut() {
        postgres.notifications.url =
            listen_url.map(|_| SecretRef::Env(POSTGRES_LISTEN_URL_VAR.to_owned()));
    }
    let at = |name: &str| match name {
        POSTGRES_URL_VAR => Some(OsString::from(url.clone())),
        POSTGRES_LISTEN_URL_VAR => listen_url.map(OsString::from),
        _ => None,
    };
    let secrets = SecretSource {
        env_var: &at,
        read_file: &|_| Err(io::Error::other("no secret files in these tests")),
    };
    let (logs, _guard) = crate::test_support::logging();

    let opened = match opening {
        Opening::Serving => open(&config, &secrets).await,
        Opening::Migrating => open_for_migration(&config, &secrets, retry_in_milliseconds(1)).await,
    };

    assert!(opened.is_err(), "nothing listens there");
    logs.text()
}

#[tokio::test]
async fn opening_a_postgres_whose_commands_are_plaintext_logs_the_warning_and_a_secured_one_logs_none()
 {
    for opening in [Opening::Serving, Opening::Migrating] {
        let plaintext = logged_opening(opening, "", None).await;
        let secured = logged_opening(opening, "?sslmode=require", None).await;

        assert_eq!(
            plaintext.matches(PLAINTEXT_WARNING).count(),
            1,
            "{plaintext}"
        );
        assert!(plaintext.contains("WARN"), "{plaintext}");
        assert!(!secured.contains("not encrypted"), "{secured}");
    }
}

#[tokio::test]
async fn a_serving_postgres_logs_the_warning_about_listen_connections_it_opens_and_a_migrating_one_none()
 {
    let serving =
        logged_opening(Opening::Serving, "?sslmode=require", Some(PLAINTEXT_LISTEN)).await;
    let migrating = logged_opening(
        Opening::Migrating,
        "?sslmode=require",
        Some(PLAINTEXT_LISTEN),
    )
    .await;

    assert_eq!(serving.matches(LISTEN_WARNING).count(), 1, "{serving}");
    assert!(!migrating.contains("not encrypted"), "{migrating}");
}

#[test]
fn a_postgres_whose_schema_is_not_an_identifier_is_refused() {
    let mut config = postgres_config();
    config.schema = "not an identifier".to_owned();
    let at = postgres_at("postgres://ostrel:secret@db.invalid:5432/ostrel".to_owned());
    let secrets = SecretSource {
        env_var: &at,
        read_file: &|_| Err(io::Error::other("no secret files in these tests")),
    };

    let error = postgres_settings(&config, &secrets).expect_err("the schema is refused");

    assert_eq!(
        error.to_string(),
        "the backend settings are unusable: backend.postgres.schema \"not an identifier\" is not a plain identifier: it is 1 to 63 bytes, begins with a lowercase letter or an underscore, holds only lowercase letters, digits and underscores, and does not begin with pg_"
    );
}

/// Several Redis endpoints, each read from a variable of its own.
fn sharded_redis(count: usize) -> RedisConfig {
    RedisConfig {
        endpoints: (0..count)
            .map(|n| RedisEndpoint::new(SecretRef::Env(format!("OSTREL_REDIS_SHARD_{n}"))))
            .collect(),
        ..redis_config()
    }
}

fn shards_at(addresses: &[std::net::SocketAddr]) -> impl Fn(&str) -> Option<OsString> + use<> {
    let urls: Vec<String> = addresses
        .iter()
        .map(|address| format!("redis://{address}/"))
        .collect();
    move |name| {
        let index = name
            .strip_prefix("OSTREL_REDIS_SHARD_")?
            .parse::<usize>()
            .ok()?;
        urls.get(index).map(OsString::from)
    }
}

#[tokio::test]
async fn a_shard_nothing_listens_on_cannot_be_reached_and_is_named_by_its_index() {
    let (_held_0, first) = crate::test_support::refusing();
    let (_held_1, second) = crate::test_support::refusing();
    let env = shards_at(&[first, second]);
    let secrets = SecretSource {
        env_var: &env,
        read_file: &|_| Err(io::Error::other("no secret files in these tests")),
    };
    let config = BackendConfig {
        redis: Some(sharded_redis(2)),
        ..redis()
    };

    let error = open(&config, &secrets)
        .await
        .err()
        .expect("nothing listens there");

    assert!(
        error
            .to_string()
            .starts_with("shard 0 of the backend cannot be reached: cannot connect to Redis: "),
        "{error}"
    );
}

#[tokio::test]
async fn several_endpoints_that_name_one_server_are_refused_before_a_connection_is_tried() {
    let env = |name: &str| {
        name.starts_with("OSTREL_REDIS_SHARD_")
            .then(|| OsString::from("redis://redis.invalid:6379/"))
    };
    let secrets = SecretSource {
        env_var: &env,
        read_file: &|_| Err(io::Error::other("no secret files in these tests")),
    };
    let config = BackendConfig {
        redis: Some(sharded_redis(2)),
        ..redis()
    };

    let error = open(&config, &secrets)
        .await
        .err()
        .expect("two endpoints are one server");

    assert!(
        error.to_string().contains("backend.redis.shards"),
        "{error}"
    );
}

#[test]
fn one_endpoint_is_one_backend_and_several_are_sharded() {
    assert_eq!(shard_count_of(&redis_config()), 1);
    assert_eq!(shard_count_of(&sharded_redis(4)), 4);
}
