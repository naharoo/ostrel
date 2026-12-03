use std::io;
use std::sync::{Arc, Mutex as TestMutex};

use ostrel_backend::BackendError;
use ostrel_backend::conformance::call_every_method;
use redis::AsyncCommands;

use super::*;
use crate::layout::{LAYOUT_VERSION, LayoutCheckError, check_layout};
use crate::scripts::ScriptName;
use crate::test_support::TestRedis;

const PREFIX: &str = "test:";

async fn connect(redis: &TestRedis) -> RedisBackend {
    RedisBackend::connect(redis.settings(PREFIX)).await.unwrap()
}

fn internal_source(error: &BackendError) -> &RedisBackendError {
    let BackendError::Internal { source } = error else {
        panic!("expected an internal error, got {error:?}");
    };
    source.downcast_ref::<RedisBackendError>().unwrap()
}

async fn stored_keys(redis: &TestRedis) -> Vec<String> {
    let mut keys: Vec<String> = redis.admin().await.keys("*").await.unwrap();
    keys.sort();
    keys
}

async fn redis_time_micros(redis: &TestRedis) -> i64 {
    let (seconds, micros): (i64, i64) = redis::cmd("TIME")
        .query_async(&mut redis.admin().await)
        .await
        .unwrap();
    seconds * 1_000_000 + micros
}

/// Collects formatted log output, standing in for the node's log.
#[derive(Clone, Default)]
struct CapturedLog(Arc<TestMutex<Vec<u8>>>);

impl CapturedLog {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

impl io::Write for CapturedLog {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .map_err(|_poisoned| io::Error::other("the captured log is poisoned"))?
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn declares_a_durable_multi_node_backend_with_notifications_and_native_expiry() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;

    assert_eq!(
        backend.capabilities(),
        &Capabilities {
            native_expiry: true,
            notifications: true,
            durable: true,
            multi_node: true,
            max_value_bytes: 512 * 1024 * 1024,
        }
    );
}

#[tokio::test]
async fn connect_loads_every_script() {
    let redis = TestRedis::start().await;

    let backend = connect(&redis).await;

    let mut command = redis::cmd("SCRIPT");
    command.arg("EXISTS");
    for name in ScriptName::ALL {
        command.arg(&backend.scripts.script(name).sha);
    }
    let loaded: Vec<bool> = command.query_async(&mut redis.admin().await).await.unwrap();
    assert_eq!(loaded, [true, true]);
}

#[tokio::test]
async fn connect_refuses_a_redis_that_evicts() {
    let redis = TestRedis::start_with(&["--maxmemory-policy", "volatile-lru"]).await;

    let error = RedisBackend::connect(redis.settings(PREFIX))
        .await
        .err()
        .unwrap();
    let ConnectError::EvictionPolicy { policy } = &error else {
        panic!("expected the eviction policy to be refused, got {error:?}");
    };
    assert_eq!(policy, "volatile-lru");
}

#[tokio::test]
async fn connect_warns_when_the_eviction_policy_cannot_be_verified() {
    let redis = TestRedis::start().await;
    redis
        .add_user("ostrel", "pw", &["~*", "&*", "+@all", "-config"])
        .await;
    let log = CapturedLog::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .without_time()
        .with_writer(move || writer.clone())
        .finish();
    let _default = tracing::subscriber::set_default(subscriber);

    let connected = RedisBackend::connect(crate::test_support::settings_for(
        &redis.url_for("ostrel", "pw"),
        PREFIX,
    ))
    .await;
    assert!(connected.is_ok());
    assert_eq!(
        log.text(),
        " WARN ostrel_backend_redis::backend: cannot verify that Redis maxmemory-policy is noeviction; make sure \
         it is, as eviction silently loses Backend state error=NoPerm: this user has no permissions to run the \
         'config|get' command\n"
    );
}

#[tokio::test]
async fn connect_fails_when_redis_is_unreachable() {
    let settings = crate::test_support::settings_for("redis://127.0.0.1:1", PREFIX);
    let error = RedisBackend::connect(settings).await.err().unwrap();

    let ConnectError::Unreachable { source } = &error else {
        panic!("expected Redis to be unreachable, got {error:?}");
    };
    assert!(source.is_connection_refusal(), "{source}");
}

#[tokio::test]
async fn now_is_redis_time() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;

    let before = redis_time_micros(&redis).await;
    let now = backend.now().await.unwrap().unix_micros();
    let after = redis_time_micros(&redis).await;

    assert!(
        before <= now && now <= after,
        "{before} <= {now} <= {after}"
    );
}

#[tokio::test]
async fn now_fails_as_not_executed_when_no_connection_can_be_made() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    redis.container.stop().await.unwrap();
    let _on_the_lost_connections = (backend.now().await, backend.now().await);
    let error = backend.now().await.unwrap_err();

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

#[tokio::test]
async fn there_is_no_layout_before_the_first_migrate() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;

    assert_eq!(backend.layout_version().await.unwrap(), None);
}

#[tokio::test]
async fn migrate_writes_the_layout_version() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;

    backend.migrate(LAYOUT_VERSION).await.unwrap();

    assert_eq!(backend.layout_version().await.unwrap(), Some(1));
    let stored: String = redis.admin().await.get("test:meta:layout").await.unwrap();
    assert_eq!(stored, "1");
}

#[tokio::test]
async fn migrate_is_idempotent() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;

    backend.migrate(LAYOUT_VERSION).await.unwrap();
    backend.migrate(LAYOUT_VERSION).await.unwrap();

    assert_eq!(backend.layout_version().await.unwrap(), Some(1));
    assert_eq!(stored_keys(&redis).await, ["test:meta:layout"]);
}

#[tokio::test]
async fn migrate_rejects_a_layout_this_node_does_not_support_and_writes_nothing() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    for to in [0, 2] {
        let error = backend.migrate(to).await.unwrap_err();

        let BackendError::Invalid { detail } = &error else {
            panic!("expected an invalid request, got {error:?}");
        };
        assert_eq!(
            detail,
            &format!("cannot migrate to layout {to}: this node supports layout 1 only")
        );
    }
    assert_eq!(backend.layout_version().await.unwrap(), None);
}

#[tokio::test]
async fn migrate_never_downgrades_a_newer_layout() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    redis
        .admin()
        .await
        .set::<_, _, ()>("test:meta:layout", "2")
        .await
        .unwrap();
    let error = backend.migrate(LAYOUT_VERSION).await.unwrap_err();

    let BackendError::Conflict { detail } = &error else {
        panic!("expected a conflict, got {error:?}");
    };
    assert_eq!(
        detail,
        "the backend layout 2 is newer than layout 1; a migration never downgrades"
    );
    assert_eq!(backend.layout_version().await.unwrap(), Some(2));
    assert_eq!(
        check_layout(backend.layout_version().await.unwrap()),
        Err(LayoutCheckError::Newer {
            found: 2,
            supported: 1
        })
    );
}

#[tokio::test]
async fn an_unreadable_layout_is_an_internal_error() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    redis
        .admin()
        .await
        .set::<_, _, ()>("test:meta:layout", "one")
        .await
        .unwrap();

    let read = backend.layout_version().await.unwrap_err();
    let migrated = backend.migrate(LAYOUT_VERSION).await.unwrap_err();

    for error in [read, migrated] {
        assert_eq!(
            internal_source(&error),
            &RedisBackendError::LayoutUnreadable {
                stored: "one".to_owned()
            }
        );
    }
}

#[tokio::test]
async fn writes_only_keys_under_its_prefix() {
    let redis = TestRedis::start().await;
    let backend = RedisBackend::connect(redis.settings("tenant-a/"))
        .await
        .unwrap();

    backend.migrate(LAYOUT_VERSION).await.unwrap();

    assert_eq!(stored_keys(&redis).await, ["tenant-a/meta:layout"]);
}

#[tokio::test]
async fn backends_with_different_prefixes_do_not_share_state() {
    let redis = TestRedis::start().await;
    let first = RedisBackend::connect(redis.settings("first:"))
        .await
        .unwrap();
    let second = RedisBackend::connect(redis.settings("second:"))
        .await
        .unwrap();

    first.migrate(LAYOUT_VERSION).await.unwrap();

    assert_eq!(first.layout_version().await.unwrap(), Some(1));
    assert_eq!(second.layout_version().await.unwrap(), None);
}

#[tokio::test]
async fn every_method_not_implemented_yet_fails_as_an_internal_error_naming_it() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let implemented = ["now", "layout_version", "migrate"];

    let called = call_every_method(&backend).await;

    for call in called
        .iter()
        .filter(|call| !implemented.contains(&call.method))
    {
        let error = call.result.as_ref().unwrap_err();
        assert_eq!(
            internal_source(error),
            &RedisBackendError::NotImplemented {
                method: call.method
            }
        );
    }
    assert_eq!(called.len() - implemented.len(), 39);
}

#[cfg(feature = "test-clock")]
mod test_clock {
    use std::time::Duration;

    use ostrel_backend::ManualClock;
    use ostrel_proto::identifiers::Ts;

    use super::*;

    #[tokio::test]
    async fn now_is_the_injected_clock_time() {
        let redis = TestRedis::start().await;
        let clock = Arc::new(ManualClock::new(Ts::try_from(1_000).unwrap()));
        let backend = RedisBackend::connect_with_clock(redis.settings(PREFIX), Arc::clone(&clock))
            .await
            .unwrap();

        let first = backend.now().await.unwrap();
        clock.advance(Duration::from_micros(5)).unwrap();
        let advanced = backend.now().await.unwrap();

        assert_eq!(first, Ts::try_from(1_000).unwrap());
        assert_eq!(advanced, Ts::try_from(1_005).unwrap());
    }
}
