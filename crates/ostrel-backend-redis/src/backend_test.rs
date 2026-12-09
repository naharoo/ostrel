use std::collections::BTreeMap;
use std::num::NonZeroU32;

use bytes::Bytes;
use ostrel_backend::conformance::call_every_method;
use ostrel_backend::types::{
    Admission, AppErrorBlob, AttemptProgress, AttemptState, CallFilter, CallSelector, CallState,
    CallSummary, CancelRequest, CancelResult, Capabilities, LedTo, Made, NewCall, Page, Paged,
    ResolveReason, ResolveTarget, StateFilter, Transition,
};
use ostrel_backend::{BackendError, LAYOUT_VERSION, LayoutCheckError, check_layout};
use ostrel_proto::identifiers::{AttemptNumber, CallId, GroupName, NodeId};
use ostrel_proto::ostrel::gateway::v1::{ExchangePattern, Executed, Outcome, OutcomeCode};
use redis::AsyncCommands;

use super::*;
use crate::scripts::ScriptName;
use crate::test_support::{CapturedLog, TestRedis, sample_call as sample_call_of_a_past_deadline};

const PREFIX: &str = "test:";

/// The sample call with a deadline far beyond the real time these tests run at, so that nothing dispatches it at
/// or past its deadline.
fn sample_call() -> NewCall {
    NewCall {
        deadline: Ts::try_from(4_000_000_000_000_000).unwrap(),
        ..sample_call_of_a_past_deadline()
    }
}

async fn connect(redis: &TestRedis) -> RedisBackend {
    RedisBackend::connect(redis.settings(PREFIX)).await.unwrap()
}

fn internal_source(error: &BackendError) -> &RedisBackendError {
    let BackendError::Internal { source } = error else {
        panic!("expected an internal error, got {error:?}");
    };
    source.downcast_ref::<RedisBackendError>().unwrap()
}

/// Every key the Backend stores, less the one in which an injected clock keeps the latest time its scripts were
/// given, which is the clock's and not the Backend's.
async fn stored_keys(redis: &TestRedis) -> Vec<String> {
    let mut keys: Vec<String> = redis.admin().await.keys("*").await.unwrap();
    keys.retain(|key| !key.ends_with(":time:injected"));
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
    assert_eq!(loaded, [true; ScriptName::ALL.len()]);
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
    let _default = crate::test_support::set_logger(subscriber);

    let connected = RedisBackend::connect(crate::test_support::settings_for(
        &redis.url_for("ostrel", "pw"),
        PREFIX,
    ))
    .await
    .unwrap();
    assert_eq!(
        connected.capabilities(),
        &Capabilities {
            native_expiry: true,
            notifications: true,
            durable: true,
            multi_node: true,
            max_value_bytes: 512 * 1024 * 1024,
        }
    );
    assert_eq!(
        log.text(),
        " WARN ostrel_backend_redis::backend: cannot verify that Redis maxmemory-policy is noeviction; make sure \
         it is, as eviction silently loses Backend state error=NoPerm: this user has no permissions to run the \
         'config|get' command\n"
    );
}

#[tokio::test]
async fn connect_fails_when_redis_refuses_the_pub_sub_connection() {
    let redis = TestRedis::start_with(&["--maxclients", "2"]).await;

    let error = RedisBackend::connect(redis.settings(PREFIX))
        .await
        .err()
        .unwrap();

    let ConnectError::Unreachable { source } = &error else {
        panic!("expected Redis to be unreachable, got {error:?}");
    };
    assert_eq!(source.to_string(), "broken pipe");
}

#[tokio::test]
async fn connect_fails_when_redis_is_unreachable() {
    let (_held, address) = crate::test_support::refusing();
    let settings = crate::test_support::settings_for(&format!("redis://{address}"), PREFIX);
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
    let implemented = [
        "now",
        "layout_version",
        "migrate",
        "put_revision",
        "delete_contract",
        "contracts",
        "revision",
        "revisions",
        "node_heartbeat",
        "node_leave",
        "nodes",
        "register",
        "renew",
        "deregister",
        "members",
        "registrations",
        "admit",
        "wait",
        "dispatch",
        "claim_invocations",
        "complete",
        "resolve",
        "progress",
        "cancel",
        "call",
        "calls",
        "result",
        "branch_results",
        "dedup_record",
        "claim_expired",
        "ack_expired",
        "sweep",
        "subscribe",
        "unsubscribe",
        "notify",
    ];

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
    assert_eq!(called.len() - implemented.len(), 8);
}

const ORDERS: &str = "acme.orders.v1";
const CREATE: &str = "acme.orders.v1.Orders/Create";
const HASH: &str = "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn orders() -> ContractPackage {
    ORDERS.parse().unwrap()
}

fn create() -> OpId {
    CREATE.parse().unwrap()
}

fn revision_write() -> RevisionWrite {
    RevisionWrite {
        package: orders(),
        content_hash: HASH.parse().unwrap(),
        descriptor_set: Bytes::from_static(&[0, 1, 255]),
        pushed_by: "admin".to_owned(),
        forced: false,
        change_summary: "first".to_owned(),
    }
}

fn node_info() -> NodeInfo {
    NodeInfo {
        node_id: NodeId::generate(),
        version: "1.0.0".to_owned(),
        started_at: Ts::try_from(5).unwrap(),
    }
}

fn registration(group: &str) -> Registration {
    Registration {
        reg_id: RegId::generate(),
        client_id: "client-a".to_owned(),
        session_id: SessionId::try_from("s1").unwrap(),
        node_id: NodeId::generate(),
        group: group.parse().unwrap(),
        ops: vec![create()],
        capacity: 4,
        labels: BTreeMap::from([("zone".to_owned(), "a".to_owned())]),
        lease_ttl: Duration::from_secs(30),
    }
}

fn members_entry(group: &str, reg_id: RegId) -> String {
    format!("{group}\u{1f}{reg_id}")
}

async fn text_hash(redis: &TestRedis, key: &str) -> BTreeMap<String, String> {
    redis.admin().await.hgetall(key).await.unwrap()
}

async fn scored(redis: &TestRedis, key: &str) -> Vec<(String, i64)> {
    redis
        .admin()
        .await
        .zrange_withscores(key, 0, -1)
        .await
        .unwrap()
}

async fn expire_time_millis(redis: &TestRedis, key: &str) -> i64 {
    redis::cmd("PEXPIRETIME")
        .arg(key)
        .query_async(&mut redis.admin().await)
        .await
        .unwrap()
}

async fn next_event(events: &mut EventStream) -> Event {
    let next = std::future::poll_fn(|cx| events.as_mut().poll_next(cx));
    tokio::time::timeout(Duration::from_secs(5), next)
        .await
        .expect("a notification arrives")
        .expect("the subscription stays open")
}

fn invalid_detail(error: BackendError) -> String {
    let BackendError::Invalid { detail } = error else {
        panic!("expected an invalid request, got {error:?}");
    };
    detail
}

#[tokio::test]
async fn put_revision_stores_the_contract_under_its_keys() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;

    backend
        .put_revision(revision_write(), Seq::ZERO)
        .await
        .unwrap();

    let contract = text_hash(&redis, "test:contract:acme.orders.v1").await;
    let meta: BTreeMap<String, String> = serde_json::from_str(&contract["rev:1:meta"]).unwrap();
    let pushed_at = backend.revisions(&orders()).await.unwrap()[0].pushed_at;
    assert_eq!(
        contract.keys().collect::<Vec<_>>(),
        ["deleted", "latest", "rev:1:hash", "rev:1:meta"]
    );
    assert_eq!(contract["latest"], "1");
    assert_eq!(contract["deleted"], "0");
    assert_eq!(contract["rev:1:hash"], HASH);
    assert_eq!(
        meta,
        BTreeMap::from([
            ("change_summary".to_owned(), "first".to_owned()),
            ("forced".to_owned(), "0".to_owned()),
            ("pushed_at".to_owned(), pushed_at.to_string()),
            ("pushed_by".to_owned(), "admin".to_owned()),
        ])
    );
    let blob: Vec<u8> = redis
        .admin()
        .await
        .get("test:contract:acme.orders.v1:blob:1")
        .await
        .unwrap();
    assert_eq!(blob, [0, 1, 255]);
    let seq: String = redis.admin().await.get("test:contracts:seq").await.unwrap();
    assert_eq!(seq, "1");
    assert_eq!(
        scored(&redis, "test:contracts:log").await,
        [(ORDERS.to_owned(), 1)]
    );
}

#[tokio::test]
async fn delete_contract_removes_every_revision_and_descriptor_set_but_keeps_the_revision_number() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    backend
        .put_revision(revision_write(), Seq::ZERO)
        .await
        .unwrap();

    backend
        .delete_contract(&orders(), Seq::from(1))
        .await
        .unwrap();

    assert_eq!(
        text_hash(&redis, "test:contract:acme.orders.v1").await,
        BTreeMap::from([
            ("deleted".to_owned(), "1".to_owned()),
            ("latest".to_owned(), "1".to_owned()),
        ])
    );
    assert_eq!(
        stored_keys(&redis).await,
        [
            "test:contract:acme.orders.v1",
            "test:contracts:log",
            "test:contracts:seq"
        ]
    );
    assert_eq!(
        scored(&redis, "test:contracts:log").await,
        [(ORDERS.to_owned(), 2)]
    );
}

#[tokio::test]
async fn a_contracts_sequence_at_the_exact_integer_limit_fails_the_write_and_changes_nothing() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let limit = "9007199254740992";
    redis
        .admin()
        .await
        .set::<_, _, ()>("test:contracts:seq", limit)
        .await
        .unwrap();

    let error = backend
        .put_revision(revision_write(), Seq::from(9_007_199_254_740_992))
        .await
        .unwrap_err();

    assert_eq!(internal_source(&error), &RedisBackendError::SeqExhausted);
    assert_eq!(stored_keys(&redis).await, ["test:contracts:seq"]);
}

#[tokio::test]
async fn a_contract_at_the_last_revision_number_cannot_be_pushed_again() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    redis
        .admin()
        .await
        .hset_multiple::<_, _, _, ()>(
            "test:contract:acme.orders.v1",
            &[("latest", "4294967295"), ("deleted", "1")],
        )
        .await
        .unwrap();

    let error = backend
        .put_revision(revision_write(), Seq::ZERO)
        .await
        .unwrap_err();

    assert_eq!(
        internal_source(&error),
        &RedisBackendError::RevisionsExhausted { package: orders() }
    );
    assert_eq!(backend.contracts(Seq::ZERO).await.unwrap().seq, Seq::ZERO);
}

#[tokio::test]
async fn node_heartbeat_stores_the_node_its_lease_and_its_node_lease_entry_expiring_natively() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let info = node_info();
    let node_key = format!("test:node:{}", info.node_id);

    backend
        .node_heartbeat(&info, Duration::from_secs(15))
        .await
        .unwrap();

    let leases = scored(&redis, "test:nodes").await;
    let [(listed, expires_at)] = leases.as_slice() else {
        panic!("expected one node lease, got {leases:?}");
    };
    assert_eq!(listed, &info.node_id.to_string());
    assert_eq!(
        scored(&redis, "test:exp:NodeLease").await,
        [(info.node_id.to_string(), *expires_at)]
    );
    assert_eq!(
        text_hash(&redis, &node_key).await,
        BTreeMap::from([
            ("started_at".to_owned(), "5".to_owned()),
            ("version".to_owned(), "1.0.0".to_owned()),
        ])
    );
    assert_eq!(
        expire_time_millis(&redis, &node_key).await,
        (expires_at + 999) / 1_000
    );
}

#[tokio::test]
async fn register_stores_the_registration_its_members_entries_and_its_listing_entry() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let r = registration("blue");
    let reg_key = format!("test:reg:{}", r.reg_id);

    backend.register(r.clone()).await.unwrap();

    let stored = text_hash(&redis, &reg_key).await;
    let expires_at: i64 = stored["expires_at"].parse().unwrap();
    assert_eq!(
        stored,
        BTreeMap::from([
            ("advertised_credits".to_owned(), "4".to_owned()),
            ("capacity".to_owned(), "4".to_owned()),
            ("client".to_owned(), "client-a".to_owned()),
            ("expires_at".to_owned(), expires_at.to_string()),
            ("group".to_owned(), "blue".to_owned()),
            ("labels".to_owned(), r#"{"zone":"a"}"#.to_owned()),
            ("lease_ttl".to_owned(), "30000000".to_owned()),
            ("node".to_owned(), r.node_id.to_string()),
            (
                "ops".to_owned(),
                r#"["acme.orders.v1.Orders\/Create"]"#.to_owned()
            ),
            ("session".to_owned(), "s1".to_owned()),
        ])
    );
    assert_eq!(
        scored(&redis, &format!("test:members:{CREATE}")).await,
        [(members_entry("blue", r.reg_id), expires_at)]
    );
    assert_eq!(
        scored(&redis, "test:regs").await,
        [(r.reg_id.to_string(), 0)]
    );
    assert_eq!(
        expire_time_millis(&redis, &reg_key).await,
        (expires_at + 999) / 1_000
    );
}

#[tokio::test]
async fn a_registration_written_without_an_owner_goes_to_the_first_client_that_re_binds_it() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let r = registration("blue");
    let reg_key = format!("test:reg:{}", r.reg_id);
    backend.register(r.clone()).await.unwrap();
    redis
        .admin()
        .await
        .hdel::<_, _, ()>(&reg_key, "client")
        .await
        .unwrap();
    let listed = backend
        .registrations(
            RegFilter::default(),
            Page {
                after: None,
                limit: NonZeroU32::new(10).unwrap(),
            },
        )
        .await
        .unwrap();
    assert_eq!(listed.items[0].registration.client_id, "");

    let adopted = Registration {
        client_id: "client-b".to_owned(),
        ..r.clone()
    };
    backend.register(adopted.clone()).await.unwrap();

    assert_eq!(text_hash(&redis, &reg_key).await["client"], "client-b");
    let taken = backend
        .register(Registration {
            client_id: "client-c".to_owned(),
            ..r
        })
        .await;
    assert!(
        matches!(taken, Err(BackendError::Conflict { .. })),
        "{taken:?}"
    );
}

#[tokio::test]
async fn deregister_removes_every_key_of_the_registration() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let r = registration("blue");
    backend.register(r.clone()).await.unwrap();

    backend.deregister(&r.reg_id).await.unwrap();

    assert_eq!(stored_keys(&redis).await, Vec::<String>::new());
}

#[tokio::test]
async fn the_registrations_listing_reads_past_its_first_chunk() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let mut blue = Vec::new();
    for _ in 0..150 {
        let r = registration("blue");
        blue.push(r.reg_id);
        backend.register(r).await.unwrap();
    }
    let green = registration("green");
    backend.register(green.clone()).await.unwrap();

    let first = backend
        .registrations(
            RegFilter::default(),
            Page {
                after: None,
                limit: NonZeroU32::new(120).unwrap(),
            },
        )
        .await
        .unwrap();
    let rest = backend
        .registrations(
            RegFilter::default(),
            Page {
                after: first.next.clone(),
                limit: NonZeroU32::new(120).unwrap(),
            },
        )
        .await
        .unwrap();
    let only_green = backend
        .registrations(
            RegFilter {
                op: None,
                group: Some(GroupName::try_from("green").unwrap()),
            },
            Page {
                after: None,
                limit: NonZeroU32::new(1).unwrap(),
            },
        )
        .await
        .unwrap();

    let mut every = blue;
    every.push(green.reg_id);
    every.sort();
    let listed: Vec<RegId> = first
        .items
        .iter()
        .chain(&rest.items)
        .map(|info| info.registration.reg_id)
        .collect();
    assert_eq!(listed, every);
    assert_eq!(rest.next, None);
    assert_eq!(
        only_green
            .items
            .iter()
            .map(|info| info.registration.reg_id)
            .collect::<Vec<_>>(),
        [green.reg_id]
    );
    assert_eq!(only_green.next, None);
}

#[tokio::test]
async fn a_claimed_entry_whose_id_names_no_subject_is_an_internal_error() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    redis
        .admin()
        .await
        .zadd::<_, _, _, ()>("test:exp:NodeLease", "not-a-node", 1)
        .await
        .unwrap();

    let error = backend
        .claim_expired(ExpiryKind::NodeLease, 10, Duration::from_secs(30))
        .await
        .unwrap_err();

    assert_eq!(
        internal_source(&error),
        &RedisBackendError::ExpiryIdUnreadable {
            kind: ExpiryKind::NodeLease,
            id: "not-a-node".to_owned(),
        }
    );
}

#[tokio::test]
async fn argument_errors_are_detailed() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;

    let no_batch = backend
        .claim_expired(ExpiryKind::NodeLease, 0, Duration::from_secs(30))
        .await
        .unwrap_err();
    let foreign_cursor = backend
        .registrations(
            RegFilter::default(),
            Page {
                after: Some("elsewhere".try_into().unwrap()),
                limit: NonZeroU32::new(1).unwrap(),
            },
        )
        .await
        .unwrap_err();
    let no_channels = backend.subscribe(&[]).await.err().unwrap();
    let unknown_contract = backend
        .delete_contract(&orders(), Seq::ZERO)
        .await
        .unwrap_err();

    assert_eq!(
        invalid_detail(no_batch),
        "a claim of expired entries needs a batch of at least one"
    );
    assert_eq!(
        invalid_detail(foreign_cursor),
        "the registrations listing did not hand out cursor elsewhere"
    );
    assert_eq!(
        invalid_detail(no_channels),
        "a subscription needs at least one channel"
    );
    assert_eq!(
        invalid_detail(unknown_contract),
        "contract acme.orders.v1 has never had a revision"
    );
}

#[tokio::test]
async fn a_subscription_receives_what_the_scripts_publish() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let mut events = backend
        .subscribe(&[Channel::Contracts, Channel::Membership])
        .await
        .unwrap();

    backend
        .put_revision(revision_write(), Seq::ZERO)
        .await
        .unwrap();
    backend.register(registration("blue")).await.unwrap();

    assert_eq!(
        next_event(&mut events).await,
        Event::ContractsChanged { seq: Seq::from(1) }
    );
    assert_eq!(
        next_event(&mut events).await,
        Event::MembershipChanged { op: create() }
    );
}

fn to_default(queue_expires_at: Ts) -> DispatchSpec {
    DispatchSpec {
        target: ostrel_backend::types::Target::Group {
            span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
            branch: ostrel_proto::identifiers::Branch::Unicast,
            group: "default".parse().unwrap(),
        },
        attempt: AttemptNumber::FIRST,
        queue_expires_at,
        avoid_session: None,
        collect: None,
    }
}

fn claim_of(r: &Registration, claim_id: &str, max: u32) -> ClaimRequest {
    ClaimRequest {
        claim_id: ostrel_backend::types::ClaimId::try_from(claim_id).unwrap(),
        reg_id: r.reg_id,
        session_id: r.session_id.clone(),
        node_id: r.node_id,
        max,
        lease_ttl: Duration::from_secs(30),
    }
}

fn deadline_of(call_id: CallId) -> Resolve {
    Resolve {
        reason: ResolveReason::Deadline,
        target: ResolveTarget::Call(call_id),
        next: Next::Final,
    }
}

async fn hash_fields(redis: &TestRedis, key: &str) -> Vec<String> {
    let mut fields: Vec<String> = redis.admin().await.hkeys(key).await.unwrap();
    fields.sort();
    fields
}

async fn hash_field(redis: &TestRedis, key: &str, field: &str) -> Option<String> {
    redis.admin().await.hget(key, field).await.unwrap()
}

async fn key_exists(redis: &TestRedis, key: &str) -> bool {
    redis.admin().await.exists(key).await.unwrap()
}

const QUEUE: &str = "test:q:acme.orders.v1.Orders/Create:default";

/// A call admitted by a build that did not write the `pattern` field of the call hash.
async fn admit_as_an_earlier_build_did(
    redis: &TestRedis,
    backend: &RedisBackend,
    pattern: ExchangePattern,
) -> NewCall {
    let mut call = sample_call();
    call.record.exchange_pattern = pattern.into();
    backend.admit(call.clone()).await.unwrap();
    let removed: i64 = redis
        .admin()
        .await
        .hdel(format!("test:call:{}", call.call_id), "pattern")
        .await
        .unwrap();
    assert_eq!(removed, 1);
    call
}

#[tokio::test]
async fn a_call_admitted_without_a_stored_pattern_dispatches_naming_the_pattern_of_its_record() {
    for pattern in [
        ExchangePattern::RequestResponse,
        ExchangePattern::RequestStream,
        ExchangePattern::StreamRequest,
        ExchangePattern::Channel,
    ] {
        let redis = TestRedis::start().await;
        let backend = connect(&redis).await;
        let call = admit_as_an_earlier_build_did(&redis, &backend, pattern).await;
        let queue_expires_at = Ts::try_from(redis_time_micros(&redis).await + 10_000_000).unwrap();

        let dispatched = backend
            .dispatch(&call.call_id, to_default(queue_expires_at))
            .await
            .unwrap();

        let Transition::Applied(moved) = dispatched else {
            panic!("expected the dispatch to apply, got {dispatched:?}");
        };
        assert_eq!(moved.call.exchange_pattern, pattern);
        assert_eq!(moved.call.op, call.op);
    }
}

#[tokio::test]
async fn a_call_admitted_without_a_stored_pattern_cancels_naming_the_pattern_of_its_record() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let call =
        admit_as_an_earlier_build_did(&redis, &backend, ExchangePattern::RequestStream).await;

    let cancelled = backend
        .cancel(
            CallSelector::CallId(call.call_id),
            CancelRequest {
                reason: "no".to_owned(),
                by: "client".to_owned(),
            },
        )
        .await
        .unwrap();

    let CancelResult::Finished { moved, .. } = cancelled else {
        panic!("expected the cancel to finish the call, got {cancelled:?}");
    };
    assert_eq!(moved.call.exchange_pattern, ExchangePattern::RequestStream);
    assert_eq!(moved.call.op, call.op);
}

/// Admits, queues and has a responder claim a request-stream call, then removes the `pattern` field of its call
/// hash as a build that did not write it left the hash. Returns the claimed attempt.
async fn run_as_an_earlier_build_did(
    redis: &TestRedis,
    backend: &RedisBackend,
    call: &mut NewCall,
) -> AttemptRef {
    call.record.exchange_pattern = ExchangePattern::RequestStream.into();
    let attempt = run_call(redis, backend, call).await;
    let removed: i64 = redis
        .admin()
        .await
        .hdel(format!("test:call:{}", call.call_id), "pattern")
        .await
        .unwrap();
    assert_eq!(removed, 1);
    attempt
}

fn result_ok() -> AttemptResult {
    AttemptResult::Ok {
        result: Bytes::from_static(b"order 42"),
    }
}

#[tokio::test]
async fn a_call_admitted_without_a_stored_pattern_completes_and_replays_naming_its_pattern() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let mut call = sample_call();
    call.record.policy.as_mut().unwrap().result_retention_ms = 900_000;
    let attempt = run_as_an_earlier_build_did(&redis, &backend, &mut call).await;

    let first = backend
        .complete(&attempt, result_ok(), Next::Final)
        .await
        .unwrap();
    let replay = backend
        .complete(&attempt, result_ok(), Next::Final)
        .await
        .unwrap();

    for (completion, made) in [(first, Made::New), (replay, Made::Replay)] {
        let Completion::Accepted { moved, .. } = completion else {
            panic!("expected the result to be accepted, got {completion:?}");
        };
        assert_eq!(moved.made, made);
        assert_eq!(moved.call.exchange_pattern, ExchangePattern::RequestStream);
        assert_eq!(moved.call.op, call.op);
    }
}

#[tokio::test]
async fn a_call_admitted_without_a_stored_pattern_completes_naming_its_pattern_when_nothing_is_retained()
 {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let mut call = sample_call();
    let attempt = run_as_an_earlier_build_did(&redis, &backend, &mut call).await;

    let completion = backend
        .complete(&attempt, result_ok(), Next::Final)
        .await
        .unwrap();

    let Completion::Accepted { moved, .. } = completion else {
        panic!("expected the result to be accepted, got {completion:?}");
    };
    assert_eq!(moved.made, Made::New);
    assert_eq!(moved.call.exchange_pattern, ExchangePattern::RequestStream);
}

#[tokio::test]
async fn a_call_admitted_without_a_stored_pattern_cancels_and_replays_naming_its_pattern() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let mut call = sample_call();
    run_as_an_earlier_build_did(&redis, &backend, &mut call).await;
    let cancel = || {
        backend.cancel(
            CallSelector::CallId(call.call_id),
            CancelRequest {
                reason: "no".to_owned(),
                by: "client".to_owned(),
            },
        )
    };

    let first = cancel().await.unwrap();
    let replay = cancel().await.unwrap();

    for (cancelled, made) in [(first, Made::New), (replay, Made::Replay)] {
        let CancelResult::Stopping { moved, .. } = cancelled else {
            panic!("expected the running call to be stopping, got {cancelled:?}");
        };
        assert_eq!(moved.made, made);
        assert_eq!(moved.call.exchange_pattern, ExchangePattern::RequestStream);
        assert_eq!(moved.call.op, call.op);
    }
}

#[tokio::test]
async fn a_call_admitted_without_a_stored_pattern_resolves_naming_its_pattern() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let mut call = sample_call();
    run_as_an_earlier_build_did(&redis, &backend, &mut call).await;

    let resolved = backend
        .resolve(Resolve {
            reason: ResolveReason::Fail {
                outcome: Outcome {
                    code: OutcomeCode::Internal.into(),
                    ..Outcome::default()
                },
            },
            target: ResolveTarget::Call(call.call_id),
            next: Next::Final,
        })
        .await
        .unwrap();

    let Transition::Applied(moved) = resolved else {
        panic!("expected the failure to apply, got {resolved:?}");
    };
    assert_eq!(moved.made, Made::New);
    assert_eq!(moved.call.exchange_pattern, ExchangePattern::RequestStream);
    assert_eq!(moved.call.op, call.op);
}

#[tokio::test]
async fn admit_stores_the_call_its_watchdog_and_deadline_entries_and_lists_it_active() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let call = sample_call_of_a_past_deadline();
    let call_key = format!("test:call:{}", call.call_id);
    let id = call.call_id.to_string();

    backend.admit(call.clone()).await.unwrap();

    assert_eq!(
        hash_fields(&redis, &call_key).await,
        [
            "admitted_at",
            "br::current_attempt",
            "br::redeliveries",
            "br::retries",
            "br::state",
            "client_id",
            "deadline",
            "dispatch_grace",
            "init",
            "op",
            "pattern",
            "result_retention",
            "scope",
            "span",
            "state",
            "tenant",
        ]
    );
    let stored_init: Vec<u8> = redis.admin().await.hget(&call_key, "init").await.unwrap();
    assert_eq!(stored_init, prost::Message::encode_to_vec(&call.record));
    let admitted_at: i64 = hash_field(&redis, &call_key, "admitted_at")
        .await
        .unwrap()
        .parse()
        .unwrap();
    for (field, value) in [
        ("op", CREATE.to_owned()),
        ("pattern", "1".to_owned()),
        ("state", "ADMITTED".to_owned()),
        ("br::state", "ADMITTED".to_owned()),
        ("br::current_attempt", "1".to_owned()),
        ("deadline", "61000000".to_owned()),
        ("dispatch_grace", "5000000".to_owned()),
        ("result_retention", "0".to_owned()),
    ] {
        assert_eq!(
            hash_field(&redis, &call_key, field).await,
            Some(value),
            "{field}"
        );
    }
    assert_eq!(
        scored(&redis, "test:exp:Dispatch").await,
        [(id.clone(), admitted_at + 5_000_000)]
    );
    assert_eq!(
        scored(&redis, "test:exp:CallDeadline").await,
        [(id.clone(), 61_000_000)]
    );
    assert_eq!(
        scored(&redis, "test:calls:active").await,
        [(id.clone(), admitted_at)]
    );
    assert_eq!(scored(&redis, "test:calls").await, [(id, 0)]);
}

const WAITING_INDEX: &str = "test:calls:waiting:acme.orders.v1.Orders/Create";

async fn waiting_call(redis: &TestRedis, backend: &RedisBackend) -> NewCall {
    waiting_for(redis, backend, 5_000_000).await
}

/// A call that waits until `wait_micros` after now.
async fn waiting_for(redis: &TestRedis, backend: &RedisBackend, wait_micros: i64) -> NewCall {
    let mut call = sample_call();
    call.deadline = Ts::try_from(redis_time_micros(redis).await + 60_000_000).unwrap();
    backend.admit(call.clone()).await.unwrap();
    let until = Ts::try_from(redis_time_micros(redis).await + wait_micros).unwrap();
    backend.wait(&call.call_id, until, None).await.unwrap();
    call
}

fn unclaimed_failure(call_id: CallId, next: Next) -> Resolve {
    Resolve {
        reason: ResolveReason::Fail {
            outcome: Outcome {
                code: OutcomeCode::NoResponders.into(),
                ..Outcome::default()
            },
        },
        target: ResolveTarget::Unclaimed {
            call_id,
            attempt: AttemptNumber::FIRST,
        },
        next,
    }
}

fn names_of(listed: &[(String, i64)]) -> Vec<String> {
    let mut names: Vec<String> = listed.iter().map(|(name, _)| name.clone()).collect();
    names.sort();
    names
}

#[tokio::test]
async fn a_call_is_in_the_waiting_index_of_its_op_from_its_wait_until_it_leaves_waiting() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let dispatched = waiting_call(&redis, &backend).await;
    let ended = waiting_for(&redis, &backend, 0).await;
    let retried = waiting_for(&redis, &backend, 0).await;
    let cancelled = waiting_call(&redis, &backend).await;
    let staying = waiting_call(&redis, &backend).await;
    let waiting = |calls: &[&NewCall]| {
        let mut ids: Vec<String> = calls.iter().map(|call| call.call_id.to_string()).collect();
        ids.sort();
        ids
    };
    let all = [&dispatched, &ended, &retried, &cancelled, &staying];
    assert_eq!(
        names_of(&scored(&redis, WAITING_INDEX).await),
        waiting(&all),
        "every waiting call is in the index of its op"
    );

    let queue_expires_at = Ts::try_from(redis_time_micros(&redis).await + 10_000_000).unwrap();
    backend
        .dispatch(&dispatched.call_id, to_default(queue_expires_at))
        .await
        .unwrap();
    backend
        .resolve(unclaimed_failure(ended.call_id, Next::Final))
        .await
        .unwrap();
    let retry_at = Ts::try_from(redis_time_micros(&redis).await + 2_000_000).unwrap();
    backend
        .resolve(unclaimed_failure(retried.call_id, Next::RetryAt(retry_at)))
        .await
        .unwrap();
    backend
        .cancel(
            CallSelector::CallId(cancelled.call_id),
            CancelRequest {
                reason: "no".to_owned(),
                by: "client".to_owned(),
            },
        )
        .await
        .unwrap();

    assert_eq!(
        names_of(&scored(&redis, WAITING_INDEX).await),
        waiting(&[&staying]),
        "a call leaves the index by a dispatch, an end, a retry and a cancel"
    );
}

#[tokio::test]
async fn the_calls_of_an_op_waiting_are_listed_from_their_index_and_one_written_before_it_is_left_to_its_wait_reaper()
 {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let indexed = waiting_call(&redis, &backend).await;
    let before_the_index = waiting_call(&redis, &backend).await;
    let filter = CallFilter {
        op: Some(create()),
        state: Some(StateFilter::Is(CallState::Waiting)),
        ..CallFilter::default()
    };
    let page = || Page {
        after: None,
        limit: NonZeroU32::new(100).unwrap(),
    };
    let listed = |listing: Paged<CallSummary>| {
        let mut ids: Vec<String> = listing
            .items
            .iter()
            .map(|summary| summary.call_id.to_string())
            .collect();
        ids.sort();
        ids
    };
    let mut both = vec![
        indexed.call_id.to_string(),
        before_the_index.call_id.to_string(),
    ];
    both.sort();
    assert_eq!(
        listed(backend.calls(filter.clone(), page()).await.unwrap()),
        both
    );

    let _: i64 = redis
        .admin()
        .await
        .zrem(WAITING_INDEX, before_the_index.call_id.to_string())
        .await
        .unwrap();

    assert_eq!(
        listed(backend.calls(filter, page()).await.unwrap()),
        [indexed.call_id.to_string()],
        "a waiting call with no index entry is not listed"
    );
    assert!(
        scored(&redis, "test:exp:Wait")
            .await
            .iter()
            .any(|(name, _)| *name == before_the_index.call_id.to_string()),
        "and its Wait entry, which the reaper claims, is still there"
    );
}

#[tokio::test]
async fn listing_the_waiting_calls_of_an_op_forgets_the_index_entries_of_calls_that_are_gone() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let kept = waiting_call(&redis, &backend).await;
    let lost = waiting_call(&redis, &backend).await;
    let mut admin = redis.admin().await;
    let _: i64 = admin
        .del(format!("test:call:{}", lost.call_id))
        .await
        .unwrap();
    for number in 0..250 {
        for prefix in ["!ghost-", "~ghost-"] {
            let _: i64 = admin
                .zadd(WAITING_INDEX, format!("{prefix}{number:03}"), 0)
                .await
                .unwrap();
        }
    }
    let filter = CallFilter {
        op: Some(create()),
        state: Some(StateFilter::Is(CallState::Waiting)),
        ..CallFilter::default()
    };

    let listed = backend
        .calls(
            filter,
            Page {
                after: None,
                limit: NonZeroU32::new(100).unwrap(),
            },
        )
        .await
        .unwrap();

    assert_eq!(
        listed
            .items
            .iter()
            .map(|summary| summary.call_id.to_string())
            .collect::<Vec<_>>(),
        [kept.call_id.to_string()],
        "the call that is gone is not listed, and the ghosts around the live one do not hide it"
    );
    assert_eq!(
        names_of(&scored(&redis, WAITING_INDEX).await),
        [kept.call_id.to_string()],
        "the listing removed every member whose call is gone"
    );
}

#[tokio::test]
async fn admit_stores_the_attempt_timers_of_the_policy_in_microseconds() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let mut call = sample_call();
    let policy = call.record.policy.as_mut().unwrap();
    policy.attempt_timeout_ms = Some(20);
    policy.progress_interval_ms = Some(10);
    let call_key = format!("test:call:{}", call.call_id);

    backend.admit(call).await.unwrap();

    assert_eq!(
        hash_field(&redis, &call_key, "attempt_timeout").await,
        Some("20000".to_owned())
    );
    assert_eq!(
        hash_field(&redis, &call_key, "progress_interval").await,
        Some("10000".to_owned())
    );
}

#[tokio::test]
async fn admitting_a_broadcast_call_stores_its_dispatch() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let mut call = sample_call();
    call.record.policy.as_mut().unwrap().dispatch =
        ostrel_proto::ostrel::Dispatch::Broadcast.into();
    let unicast = sample_call();

    backend.admit(call.clone()).await.unwrap();
    backend.admit(unicast.clone()).await.unwrap();

    assert_eq!(
        hash_field(&redis, &format!("test:call:{}", call.call_id), "dispatch").await,
        Some("BROADCAST".to_owned())
    );
    assert_eq!(
        hash_field(
            &redis,
            &format!("test:call:{}", unicast.call_id),
            "dispatch"
        )
        .await,
        None
    );
}

#[tokio::test]
async fn dispatch_enqueues_the_invocation_in_its_group_queue_with_its_queue_entry() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let call = sample_call();
    let call_key = format!("test:call:{}", call.call_id);
    backend.admit(call.clone()).await.unwrap();
    let queue_expires_at = Ts::try_from(redis_time_micros(&redis).await + 10_000_000).unwrap();

    backend
        .dispatch(&call.call_id, to_default(queue_expires_at))
        .await
        .unwrap();

    let queued = scored(&redis, QUEUE).await;
    let [(inv_id, enqueued_at)] = queued.as_slice() else {
        panic!("expected one queued invocation, got {queued:?}");
    };
    assert_eq!(inv_id, "0000000000000001");
    assert_eq!(
        text_hash(&redis, &format!("test:inv:{inv_id}")).await,
        BTreeMap::from([
            ("attempt".to_owned(), "1".to_owned()),
            ("avoid_session".to_owned(), String::new()),
            ("branch".to_owned(), String::new()),
            ("call_id".to_owned(), call.call_id.to_string()),
            ("enqueued_at".to_owned(), enqueued_at.to_string()),
            ("expires_at".to_owned(), queue_expires_at.to_string()),
        ])
    );
    assert_eq!(
        scored(&redis, "test:exp:Queue").await,
        [(
            format!("{}||1", call.call_id),
            queue_expires_at.unix_micros()
        )]
    );
    assert_eq!(scored(&redis, "test:exp:Dispatch").await, []);
    for (field, value) in [
        ("state", "QUEUED"),
        ("br::state", "QUEUED"),
        ("br::current_attempt", "1"),
        ("br::inv", inv_id.as_str()),
        ("br::group", "default"),
    ] {
        assert_eq!(
            hash_field(&redis, &call_key, field).await.as_deref(),
            Some(value),
            "{field}"
        );
    }
}

#[tokio::test]
async fn claim_takes_the_invocation_out_of_its_queue_and_keeps_the_claim_for_replay_for_60_seconds()
{
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let r = registration("default");
    backend.register(r.clone()).await.unwrap();
    let call = sample_call();
    let call_key = format!("test:call:{}", call.call_id);
    backend.admit(call.clone()).await.unwrap();
    let queue_expires_at = Ts::try_from(redis_time_micros(&redis).await + 10_000_000).unwrap();
    backend
        .dispatch(&call.call_id, to_default(queue_expires_at))
        .await
        .unwrap();

    let claimed = backend
        .claim_invocations(claim_of(&r, "claim-1", 1))
        .await
        .unwrap();

    let [invocation] = claimed.as_slice() else {
        panic!("expected one invocation, got {claimed:?}");
    };
    let lease_expires_at = invocation.lease_expires_at.unix_micros();
    let claimed_at = lease_expires_at - 30_000_000;
    let attempt_id = format!("{}||1", call.call_id);
    assert!(!key_exists(&redis, "test:inv:0000000000000001").await);
    assert_eq!(scored(&redis, QUEUE).await, []);
    assert_eq!(scored(&redis, "test:exp:Queue").await, []);
    assert_eq!(
        scored(&redis, "test:exp:AttemptLease").await,
        [(attempt_id, lease_expires_at)]
    );
    for (field, value) in [("state", "RUNNING"), ("br::state", "RUNNING")] {
        assert_eq!(
            hash_field(&redis, &call_key, field).await.as_deref(),
            Some(value),
            "{field}"
        );
    }
    let attempt = hash_field(&redis, &call_key, "att::1").await.unwrap();
    let attempt: serde_json::Value = serde_json::from_str(&attempt).unwrap();
    assert_eq!(attempt["group"], "default");
    assert_eq!(attempt["reg_id"], r.reg_id.to_string());
    assert_eq!(
        expire_time_millis(&redis, "test:claim:claim-1").await,
        (claimed_at + 60_000_000 + 999) / 1_000
    );
}

#[tokio::test]
async fn claim_drops_an_invocation_whose_call_has_moved_on() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let r = registration("default");
    backend.register(r.clone()).await.unwrap();
    let moved_on = [("br::current_attempt", "2"), ("br::state", "COMPLETED")];

    for (claim, (field, value)) in moved_on.into_iter().enumerate() {
        let call = sample_call();
        backend.admit(call.clone()).await.unwrap();
        let queue_expires_at = Ts::try_from(redis_time_micros(&redis).await + 10_000_000).unwrap();
        backend
            .dispatch(&call.call_id, to_default(queue_expires_at))
            .await
            .unwrap();
        let queued = scored(&redis, QUEUE).await;
        let [(inv_id, _)] = queued.as_slice() else {
            panic!("expected one queued invocation, got {queued:?}");
        };
        let _: () = redis
            .admin()
            .await
            .hset(format!("test:call:{}", call.call_id), field, value)
            .await
            .unwrap();

        let claimed = backend
            .claim_invocations(claim_of(&r, &format!("claim-{claim}"), 1))
            .await
            .unwrap();

        assert_eq!(claimed, Vec::new(), "{field}");
        assert!(!key_exists(&redis, &format!("test:inv:{inv_id}")).await);
        assert_eq!(scored(&redis, QUEUE).await, [], "{field}");
        assert_eq!(scored(&redis, "test:exp:Queue").await, [], "{field}");
    }
}

#[cfg(feature = "test-clock")]
#[tokio::test]
async fn the_deadline_of_a_queued_call_deletes_its_invocation_and_moves_it_to_the_completed_calls()
{
    let redis = TestRedis::start().await;
    let clock = Arc::new(ostrel_backend::ManualClock::new(
        Ts::try_from(5_000_000).unwrap(),
    ));
    let backend = RedisBackend::connect_with_clock(redis.settings(PREFIX), Arc::clone(&clock))
        .await
        .unwrap();
    let call = sample_call_of_a_past_deadline();
    let id = call.call_id.to_string();
    backend.admit(call.clone()).await.unwrap();
    let queue_expires_at = Ts::try_from(30_000_000).unwrap();
    backend
        .dispatch(&call.call_id, to_default(queue_expires_at))
        .await
        .unwrap();

    clock.set(call.deadline).unwrap();
    let resolved = backend.resolve(deadline_of(call.call_id)).await.unwrap();

    assert!(matches!(resolved, Transition::Applied(_)));
    assert!(!key_exists(&redis, "test:inv:0000000000000001").await);
    for index in [
        QUEUE,
        "test:exp:Queue",
        "test:exp:Dispatch",
        "test:exp:CallDeadline",
        "test:calls:active",
    ] {
        assert_eq!(scored(&redis, index).await, [], "{index}");
    }
    let done: Vec<String> = redis
        .admin()
        .await
        .zrange("test:calls:done", 0, -1)
        .await
        .unwrap();
    assert_eq!(done, [id]);
}

#[tokio::test]
async fn dispatch_and_claim_publish_on_the_channels_of_the_call_and_its_queue() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let r = registration("default");
    backend.register(r.clone()).await.unwrap();
    let call = sample_call();
    backend.admit(call.clone()).await.unwrap();
    let default = ostrel_backend::types::QueueGroup::Group("default".parse().unwrap());
    let mut queue_events = backend
        .subscribe(&[Channel::Queue {
            op: create(),
            group: default.clone(),
        }])
        .await
        .unwrap();
    let mut call_events = backend
        .subscribe(&[Channel::Call(call.call_id)])
        .await
        .unwrap();
    let queue_expires_at = Ts::try_from(redis_time_micros(&redis).await + 10_000_000).unwrap();

    backend
        .dispatch(&call.call_id, to_default(queue_expires_at))
        .await
        .unwrap();
    backend
        .claim_invocations(claim_of(&r, "claim-1", 1))
        .await
        .unwrap();

    assert_eq!(
        next_event(&mut queue_events).await,
        Event::Enqueued {
            op: create(),
            group: default,
        }
    );
    for state in [CallState::Queued, CallState::Running] {
        assert_eq!(
            next_event(&mut call_events).await,
            Event::CallChanged {
                call_id: call.call_id,
                state,
            }
        );
    }
}

#[tokio::test]
async fn admit_stores_the_stop_grace_in_microseconds() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let mut call = sample_call();
    call.record.stop_grace_ms = 5_000;
    let without = sample_call();

    backend.admit(call.clone()).await.unwrap();
    backend.admit(without.clone()).await.unwrap();

    assert_eq!(
        hash_field(&redis, &format!("test:call:{}", call.call_id), "stop_grace").await,
        Some("5000000".to_owned())
    );
    assert_eq!(
        hash_field(
            &redis,
            &format!("test:call:{}", without.call_id),
            "stop_grace"
        )
        .await,
        None
    );
}

/// Registers a responder, admits and queues `call` and has the responder claim it; returns the claimed attempt.
async fn run_call(redis: &TestRedis, backend: &RedisBackend, call: &NewCall) -> AttemptRef {
    let r = registration("default");
    backend.register(r.clone()).await.unwrap();
    backend.admit(call.clone()).await.unwrap();
    let queue_expires_at = Ts::try_from(redis_time_micros(redis).await + 10_000_000).unwrap();
    backend
        .dispatch(&call.call_id, to_default(queue_expires_at))
        .await
        .unwrap();
    let mut claimed = backend
        .claim_invocations(claim_of(&r, &format!("claim-of-{}", call.call_id), 1))
        .await
        .unwrap();
    claimed.pop().unwrap().attempt_ref
}

#[tokio::test]
async fn completing_a_running_call_releases_its_attempt_and_moves_it_to_the_completed_calls() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let mut call = sample_call();
    call.record.policy.as_mut().unwrap().result_retention_ms = 900_000;
    let attempt = run_call(&redis, &backend, &call).await;

    let completion = backend
        .complete(
            &attempt,
            AttemptResult::Ok {
                result: Bytes::from_static(b"order 42"),
            },
            Next::Final,
        )
        .await
        .unwrap();

    assert!(matches!(
        completion,
        Completion::Accepted { is_final: true, .. }
    ));
    for index in [
        "test:exp:AttemptLease",
        "test:exp:CallDeadline",
        "test:calls:active",
    ] {
        assert_eq!(scored(&redis, index).await, [], "{index}");
    }
    let done: Vec<String> = redis
        .admin()
        .await
        .zrange("test:calls:done", 0, -1)
        .await
        .unwrap();
    assert_eq!(done, [call.call_id.to_string()]);
    let call_key = format!("test:call:{}", call.call_id);
    for (field, value) in [("state", "COMPLETED"), ("br::state", "COMPLETED")] {
        assert_eq!(
            hash_field(&redis, &call_key, field).await.as_deref(),
            Some(value),
            "{field}"
        );
    }
}

#[tokio::test]
async fn a_completed_call_keeps_its_response_payload_and_expires_natively_with_it() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let mut call = sample_call();
    call.record.policy.as_mut().unwrap().result_retention_ms = 900_000;
    let attempt = run_call(&redis, &backend, &call).await;

    backend
        .complete(
            &attempt,
            AttemptResult::Ok {
                result: Bytes::from_static(b"order 42"),
            },
            Next::Final,
        )
        .await
        .unwrap();

    let call_key = format!("test:call:{}", call.call_id);
    let result_key = format!("{call_key}:result");
    let expires_at: i64 = hash_field(&redis, &call_key, "expires_at")
        .await
        .unwrap()
        .parse()
        .unwrap();
    let stored: Vec<u8> = redis.admin().await.get(&result_key).await.unwrap();
    assert_eq!(stored, b"order 42");
    for key in [&call_key, &result_key] {
        assert_eq!(
            expire_time_millis(&redis, key).await,
            (expires_at + 999) / 1_000,
            "{key}"
        );
    }
    for index in ["test:calls:expiry", "test:results:expiry"] {
        assert_eq!(
            scored(&redis, index).await,
            [(call.call_id.to_string(), expires_at)],
            "{index}"
        );
    }
}

#[tokio::test]
async fn a_declared_error_payload_of_any_bytes_is_read_back_as_stored() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let mut call = sample_call();
    call.record.policy.as_mut().unwrap().result_retention_ms = 900_000;
    let attempt = run_call(&redis, &backend, &call).await;
    let every_byte: Vec<u8> = (0..=255).collect();
    let declared = ostrel_proto::ostrel::gateway::v1::AppError {
        r#type: "acme.orders.v1.Ünavailable \"quoted\" \\ /".to_owned(),
        payload: every_byte,
        retryable: false,
        message: "line\nbreak\u{0}nul".to_owned(),
    };

    backend
        .complete(
            &attempt,
            AttemptResult::AppError {
                err: AppErrorBlob(Bytes::from(prost::Message::encode_to_vec(&declared))),
                retryable: false,
            },
            Next::Final,
        )
        .await
        .unwrap();

    let record = backend.call(&call.call_id).await.unwrap().unwrap();
    assert_eq!(
        record.outcome.and_then(|outcome| outcome.app_error),
        Some(declared.clone())
    );
    assert_eq!(
        record.branches[0].attempts[0]
            .outcome
            .as_ref()
            .and_then(|outcome| outcome.app_error.clone()),
        Some(declared)
    );
}

#[tokio::test]
async fn a_progress_report_of_any_text_is_read_back_as_reported() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let call = sample_call();
    let attempt = run_call(&redis, &backend, &call).await;
    let report = ostrel_proto::ostrel::gateway::v1::Progress {
        percent: Some(0),
        message: "ünïcode \"quoted\"\n\u{0}".to_owned(),
        at: None,
    };

    let before = backend.now().await.unwrap();
    let states = backend
        .progress(&[AttemptProgress {
            attempt_ref: attempt,
            session_id: SessionId::try_from("s1").unwrap(),
            node_id: NodeId::generate(),
            lease_ttl: Duration::from_secs(30),
            progress: Some(report.clone()),
        }])
        .await
        .unwrap();
    let after = backend.now().await.unwrap();

    assert_eq!(states, [AttemptState::Running]);
    let stored = backend
        .call(&call.call_id)
        .await
        .unwrap()
        .and_then(|record| record.progress)
        .unwrap();
    let stamp = stored.at.as_ref().expect("the Backend stamps the report");
    let stamped_micros = stamp.seconds * 1_000_000 + i64::from(stamp.nanos) / 1_000;
    assert!(
        before.unix_micros() <= stamped_micros && stamped_micros <= after.unix_micros(),
        "the stamp {stamped_micros} is Redis time read between {before:?} and {after:?}"
    );
    assert_eq!(
        ostrel_proto::ostrel::gateway::v1::Progress { at: None, ..stored },
        report
    );
}

#[cfg(feature = "test-clock")]
mod test_clock {
    use std::time::Duration;

    use ostrel_backend::ManualClock;
    use ostrel_proto::identifiers::Ts;

    use super::*;

    const LIMIT: i64 = 9_007_199_254_740_992;

    async fn connect_at(redis: &TestRedis, now: i64) -> (RedisBackend, Arc<ManualClock>) {
        let clock = Arc::new(ManualClock::new(Ts::try_from(now).unwrap()));
        let backend = RedisBackend::connect_with_clock(redis.settings(PREFIX), Arc::clone(&clock))
            .await
            .unwrap();
        (backend, clock)
    }

    #[tokio::test]
    async fn a_clock_installed_for_the_process_is_the_time_the_next_connection_reads() {
        let redis = TestRedis::start().await;
        let clock = Arc::new(ManualClock::new(Ts::try_from(5_000_000).unwrap()));
        crate::install_process_clock(Arc::clone(&clock) as Arc<dyn Clock>);
        let connected = RedisBackend::connect(redis.settings(PREFIX)).await;
        crate::remove_process_clock();
        let backend = connected.unwrap();

        assert_eq!(
            backend.now().await.unwrap(),
            Ts::try_from(5_000_000).unwrap()
        );
        clock.advance(Duration::from_secs(30)).unwrap();
        assert_eq!(
            backend.now().await.unwrap(),
            Ts::try_from(35_000_000).unwrap()
        );
    }

    #[tokio::test]
    async fn once_the_process_clock_is_removed_a_connection_reads_redis_time() {
        crate::install_process_clock(Arc::new(ManualClock::new(Ts::try_from(5_000_000).unwrap())));
        crate::remove_process_clock();
        let redis = TestRedis::start().await;
        let before = redis_time_micros(&redis).await;

        let reading = connect(&redis).await.now().await.unwrap().unix_micros();

        let after = redis_time_micros(&redis).await;
        assert!(before <= reading && reading <= after, "{reading}");
    }

    #[tokio::test]
    async fn under_injected_time_nothing_expires_natively() {
        let redis = TestRedis::start().await;
        let (backend, _clock) = connect_at(&redis, 1_000).await;
        let r = registration("blue");
        let info = node_info();

        backend.register(r.clone()).await.unwrap();
        backend
            .node_heartbeat(&info, Duration::from_secs(15))
            .await
            .unwrap();

        for key in [
            format!("test:reg:{}", r.reg_id),
            format!("test:node:{}", info.node_id),
        ] {
            assert_eq!(expire_time_millis(&redis, &key).await, -1, "{key}");
        }
    }

    #[tokio::test]
    async fn members_prunes_member_entries_whose_lease_has_ended() {
        let redis = TestRedis::start().await;
        let (backend, clock) = connect_at(&redis, 1_000).await;
        backend.register(registration("blue")).await.unwrap();
        clock.advance(Duration::from_secs(30)).unwrap();

        assert_eq!(backend.members(&create()).await.unwrap(), Vec::new());
        assert_eq!(
            scored(&redis, &format!("test:members:{CREATE}")).await,
            Vec::new()
        );
    }

    #[tokio::test]
    async fn registering_an_expired_reg_id_in_another_group_replaces_its_members_entry() {
        let redis = TestRedis::start().await;
        let (backend, clock) = connect_at(&redis, 1_000).await;
        let blue = registration("blue");
        backend.register(blue.clone()).await.unwrap();
        clock.advance(Duration::from_secs(30)).unwrap();
        let green = Registration {
            group: "green".parse().unwrap(),
            ..blue.clone()
        };

        backend.register(green).await.unwrap();

        assert_eq!(
            scored(&redis, &format!("test:members:{CREATE}")).await,
            [(members_entry("green", blue.reg_id), 60_001_000)]
        );
    }

    #[tokio::test]
    async fn deregistering_an_expired_registration_removes_its_keys() {
        let redis = TestRedis::start().await;
        let (backend, clock) = connect_at(&redis, 1_000).await;
        let r = registration("blue");
        backend.register(r.clone()).await.unwrap();
        clock.advance(Duration::from_secs(30)).unwrap();

        backend.deregister(&r.reg_id).await.unwrap();

        assert_eq!(stored_keys(&redis).await, Vec::<String>::new());
    }

    #[tokio::test]
    async fn a_heartbeat_ending_beyond_the_exact_integer_limit_is_invalid_and_stores_nothing() {
        let redis = TestRedis::start().await;
        let now = LIMIT - 1_000_000;
        let (backend, _clock) = connect_at(&redis, now).await;

        let error = backend
            .node_heartbeat(&node_info(), Duration::from_secs(2))
            .await
            .unwrap_err();

        assert_eq!(
            invalid_detail(error),
            format!("a ttl of 2s from {now} ends beyond the backend time range")
        );
        assert_eq!(stored_keys(&redis).await, Vec::<String>::new());
    }

    #[tokio::test]
    async fn a_lease_ending_exactly_at_the_limit_is_kept() {
        let redis = TestRedis::start().await;
        let (backend, _clock) = connect_at(&redis, LIMIT - 2_000_000).await;
        let info = node_info();

        backend
            .node_heartbeat(&info, Duration::from_secs(2))
            .await
            .unwrap();

        assert_eq!(
            scored(&redis, "test:nodes").await,
            [(info.node_id.to_string(), LIMIT)]
        );
    }

    #[tokio::test]
    async fn a_renewal_ending_beyond_the_limit_is_invalid_and_renews_nothing() {
        let redis = TestRedis::start().await;
        let (backend, clock) = connect_at(&redis, LIMIT - 6_000_000).await;
        let first = Registration {
            lease_ttl: Duration::from_secs(2),
            ..registration("blue")
        };
        let second = Registration {
            lease_ttl: Duration::from_secs(5),
            ..registration("blue")
        };
        backend.register(first.clone()).await.unwrap();
        backend.register(second.clone()).await.unwrap();
        let renewing_at = clock.advance(Duration::from_millis(1_500)).unwrap();
        let before = scored(&redis, &format!("test:members:{CREATE}")).await;

        let error = backend
            .renew(
                &SessionId::try_from("s1").unwrap(),
                &[
                    RegRenewal {
                        reg_id: first.reg_id,
                        advertised_credits: 1,
                    },
                    RegRenewal {
                        reg_id: second.reg_id,
                        advertised_credits: 1,
                    },
                ],
            )
            .await
            .unwrap_err();

        assert_eq!(
            invalid_detail(error),
            format!("a ttl of 5s from {renewing_at} ends beyond the backend time range")
        );
        assert_eq!(
            scored(&redis, &format!("test:members:{CREATE}")).await,
            before
        );
    }

    #[tokio::test]
    async fn a_claim_hiding_entries_beyond_the_limit_is_invalid() {
        let redis = TestRedis::start().await;
        let now = LIMIT - 1_000_000;
        let (backend, _clock) = connect_at(&redis, now).await;

        let error = backend
            .claim_expired(ExpiryKind::NodeLease, 1, Duration::from_secs(2))
            .await
            .unwrap_err();

        assert_eq!(
            invalid_detail(error),
            format!("a ttl of 2s from {now} ends beyond the backend time range")
        );
    }

    fn report(message: &str) -> ostrel_proto::ostrel::gateway::v1::Progress {
        ostrel_proto::ostrel::gateway::v1::Progress {
            percent: Some(10),
            message: message.to_owned(),
            at: None,
        }
    }

    async fn report_as_this_node(
        backend: &RedisBackend,
        attempt: &AttemptRef,
        report: &ostrel_proto::ostrel::gateway::v1::Progress,
    ) {
        let states = backend
            .progress(&[AttemptProgress {
                attempt_ref: attempt.clone(),
                session_id: SessionId::try_from("s1").unwrap(),
                node_id: NodeId::generate(),
                lease_ttl: Duration::from_secs(30),
                progress: Some(report.clone()),
            }])
            .await
            .unwrap();
        assert_eq!(states, [AttemptState::Running]);
    }

    /// The write of the previous layout's `progress` script, which knows no time of a report.
    async fn report_as_the_previous_node(
        redis: &TestRedis,
        call: &NewCall,
        report: &ostrel_proto::ostrel::gateway::v1::Progress,
    ) {
        let _: () = redis
            .admin()
            .await
            .hset(
                format!("test:call:{}", call.call_id),
                "progress",
                prost::Message::encode_to_vec(report),
            )
            .await
            .unwrap();
    }

    async fn read_progress(
        backend: &RedisBackend,
        call: &NewCall,
    ) -> ostrel_proto::ostrel::gateway::v1::Progress {
        backend
            .call(&call.call_id)
            .await
            .unwrap()
            .unwrap()
            .progress
            .unwrap()
    }

    fn at(micros: i64) -> ostrel_proto::identifiers::Ts {
        Ts::try_from(micros).unwrap()
    }

    #[tokio::test]
    async fn a_report_the_previous_layout_records_after_a_stamped_one_is_read_with_no_time() {
        let redis = TestRedis::start().await;
        let (backend, clock) = connect_at(&redis, 1_000_000).await;
        let call = sample_call();
        let attempt = run_call(&redis, &backend, &call).await;
        let (first, second, third) = (report("first"), report("second"), report("third"));

        report_as_this_node(&backend, &attempt, &first).await;
        assert_eq!(
            read_progress(&backend, &call).await,
            ostrel_proto::ostrel::gateway::v1::Progress {
                at: Some(at(1_000_000).into()),
                ..first
            }
        );
        report_as_the_previous_node(&redis, &call, &second).await;
        assert_eq!(
            read_progress(&backend, &call).await,
            second,
            "the report the old node wrote is not read with the time of the report it replaced"
        );

        clock.advance(Duration::from_secs(5)).unwrap();
        report_as_this_node(&backend, &attempt, &third).await;
        assert_eq!(
            read_progress(&backend, &call).await,
            ostrel_proto::ostrel::gateway::v1::Progress {
                at: Some(at(6_000_000).into()),
                ..third
            },
            "a node of this layout reporting again gives its report its own time"
        );
    }

    #[tokio::test]
    async fn a_report_the_previous_layout_records_first_or_later_is_read_with_no_time_and_a_new_node_stamps_the_next()
     {
        let redis = TestRedis::start().await;
        let (backend, clock) = connect_at(&redis, 1_000_000).await;
        let call = sample_call();
        let attempt = run_call(&redis, &backend, &call).await;
        let (old, new, later_old) = (report("old"), report("new"), report("later old"));
        let stamped = |report: &ostrel_proto::ostrel::gateway::v1::Progress, micros| {
            ostrel_proto::ostrel::gateway::v1::Progress {
                at: Some(at(micros).into()),
                ..report.clone()
            }
        };

        report_as_the_previous_node(&redis, &call, &old).await;
        assert_eq!(read_progress(&backend, &call).await, old);
        clock.advance(Duration::from_secs(2)).unwrap();
        report_as_this_node(&backend, &attempt, &new).await;
        assert_eq!(
            read_progress(&backend, &call).await,
            stamped(&new, 3_000_000)
        );
        report_as_the_previous_node(&redis, &call, &later_old).await;
        assert_eq!(read_progress(&backend, &call).await, later_old);
        report_as_the_previous_node(&redis, &call, &new).await;
        assert_eq!(
            read_progress(&backend, &call).await,
            stamped(&new, 3_000_000),
            "the one residue: an old node writing a report byte for byte equal to the stamped one"
        );
    }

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
    #[tokio::test]
    async fn an_attempt_timer_ending_beyond_the_limit_gets_no_entry() {
        let redis = TestRedis::start().await;
        let now = LIMIT - 40_000_000;
        let (backend, _clock) = connect_at(&redis, now).await;
        let r = registration("default");
        backend.register(r.clone()).await.unwrap();
        let mut call = sample_call();
        call.deadline = Ts::try_from(LIMIT).unwrap();
        let policy = call.record.policy.as_mut().unwrap();
        policy.attempt_timeout_ms = Some(60_000);
        policy.progress_interval_ms = Some(10_000);
        backend.admit(call.clone()).await.unwrap();
        backend
            .dispatch(&call.call_id, to_default(call.deadline))
            .await
            .unwrap();

        backend
            .claim_invocations(claim_of(&r, "claim-1", 1))
            .await
            .unwrap();

        let attempt_id = format!("{}||1", call.call_id);
        assert_eq!(
            scored(&redis, "test:exp:AttemptLease").await,
            [(attempt_id.clone(), now + 30_000_000)]
        );
        assert_eq!(
            scored(&redis, "test:exp:Progress").await,
            [(attempt_id, now + 10_000_000)]
        );
        assert_eq!(scored(&redis, "test:exp:AttemptTimeout").await, []);
    }

    #[tokio::test]
    async fn a_claim_whose_lease_ends_beyond_the_limit_is_invalid_and_claims_nothing() {
        let redis = TestRedis::start().await;
        let now = LIMIT - 10_000_000;
        let (backend, _clock) = connect_at(&redis, now).await;
        let r = Registration {
            lease_ttl: Duration::from_secs(5),
            ..registration("default")
        };
        backend.register(r.clone()).await.unwrap();
        let mut call = sample_call();
        call.deadline = Ts::try_from(LIMIT).unwrap();
        backend.admit(call.clone()).await.unwrap();
        backend
            .dispatch(&call.call_id, to_default(call.deadline))
            .await
            .unwrap();

        let error = backend
            .claim_invocations(claim_of(&r, "claim-1", 1))
            .await
            .unwrap_err();

        assert_eq!(
            invalid_detail(error),
            format!("a ttl of 30s from {now} ends beyond the backend time range")
        );
        assert_eq!(
            backend
                .call(&call.call_id)
                .await
                .unwrap()
                .map(|record| record.state),
            Some(CallState::Queued)
        );
        assert!(!key_exists(&redis, "test:claim:claim-1").await);
    }

    #[tokio::test]
    async fn a_dispatch_watchdog_ending_beyond_the_limit_is_invalid_and_admits_nothing() {
        let redis = TestRedis::start().await;
        let now = LIMIT - 1_000_000;
        let (backend, _clock) = connect_at(&redis, now).await;
        let mut call = sample_call();
        call.deadline = Ts::try_from(LIMIT).unwrap();

        let error = backend.admit(call.clone()).await.unwrap_err();

        assert_eq!(
            invalid_detail(error),
            format!("a ttl of 5s from {now} ends beyond the backend time range")
        );
        assert_eq!(stored_keys(&redis).await, Vec::<String>::new());
    }

    /// Admits `call` with its deadline at the limit, queues it and has a responder claim it.
    async fn run_until_the_limit(backend: &RedisBackend, call: &mut NewCall) -> AttemptRef {
        let r = registration("default");
        backend.register(r.clone()).await.unwrap();
        call.deadline = Ts::try_from(LIMIT).unwrap();
        backend.admit(call.clone()).await.unwrap();
        backend
            .dispatch(&call.call_id, to_default(call.deadline))
            .await
            .unwrap();
        let mut claimed = backend
            .claim_invocations(claim_of(&r, "claim-1", 1))
            .await
            .unwrap();
        claimed.pop().unwrap().attempt_ref
    }

    #[tokio::test]
    async fn a_heartbeat_whose_lease_ends_beyond_the_limit_is_invalid_and_renews_nothing() {
        let redis = TestRedis::start().await;
        let (backend, clock) = connect_at(&redis, LIMIT - 40_000_000).await;
        let mut call = sample_call();
        let attempt = run_until_the_limit(&backend, &mut call).await;
        let renewing_at = clock.advance(Duration::from_secs(1)).unwrap();
        let before = scored(&redis, "test:exp:AttemptLease").await;
        let entry = |lease_ttl| AttemptProgress {
            attempt_ref: attempt.clone(),
            session_id: SessionId::try_from("s2").unwrap(),
            node_id: NodeId::generate(),
            lease_ttl,
            progress: None,
        };

        let error = backend
            .progress(&[
                entry(Duration::from_secs(1)),
                entry(Duration::from_secs(60)),
            ])
            .await
            .unwrap_err();

        assert_eq!(
            invalid_detail(error),
            format!("a ttl of 60s from {renewing_at} ends beyond the backend time range")
        );
        assert_eq!(scored(&redis, "test:exp:AttemptLease").await, before);
        let record = backend.call(&call.call_id).await.unwrap().unwrap();
        assert_eq!(
            record.branches[0].attempts[0].session_id,
            SessionId::try_from("s1").unwrap()
        );
    }

    #[tokio::test]
    async fn a_stop_grace_ending_beyond_the_limit_gets_no_entry_and_never_ends() {
        let redis = TestRedis::start().await;
        let (backend, clock) = connect_at(&redis, LIMIT - 40_000_000).await;
        let mut call = sample_call();
        call.record.stop_grace_ms = 60_000;
        let attempt = run_until_the_limit(&backend, &mut call).await;

        let cancelled = backend
            .cancel(
                CallSelector::CallId(call.call_id),
                CancelRequest {
                    reason: "caller gave up".to_owned(),
                    by: "client-a".to_owned(),
                },
            )
            .await
            .unwrap();
        clock.set(Ts::try_from(LIMIT).unwrap()).unwrap();
        let grace_ended = backend
            .resolve(Resolve {
                reason: ResolveReason::StopGraceExpired,
                target: ResolveTarget::Attempt(attempt),
                next: Next::Final,
            })
            .await
            .unwrap();

        assert!(matches!(
            cancelled,
            CancelResult::Stopping { call_id, .. } if call_id == call.call_id
        ));
        assert_eq!(scored(&redis, "test:exp:StopGrace").await, []);
        assert_eq!(grace_ended, Transition::Stale);
    }

    fn cancel_request() -> CancelRequest {
        CancelRequest {
            reason: "caller gave up".to_owned(),
            by: "client-a".to_owned(),
        }
    }

    #[tokio::test]
    async fn a_completed_call_expires_its_result_retention_after_it_completed() {
        let redis = TestRedis::start().await;
        let (backend, _clock) = connect_at(&redis, 1_000).await;
        let mut call = sample_call();
        call.record.policy.as_mut().unwrap().result_retention_ms = 900_000;
        let call_key = format!("test:call:{}", call.call_id);
        backend.admit(call.clone()).await.unwrap();

        backend
            .cancel(CallSelector::CallId(call.call_id), cancel_request())
            .await
            .unwrap();

        assert_eq!(
            hash_field(&redis, &call_key, "expires_at").await,
            Some("900001000".to_owned())
        );
        assert_eq!(
            backend
                .call(&call.call_id)
                .await
                .unwrap()
                .unwrap()
                .expires_at,
            Some(Ts::try_from(900_001_000).unwrap())
        );
    }

    #[tokio::test]
    async fn a_call_retaining_its_result_beyond_the_limit_never_expires() {
        let redis = TestRedis::start().await;
        let (backend, _clock) = connect_at(&redis, LIMIT - 40_000_000).await;
        let mut call = sample_call();
        call.deadline = Ts::try_from(LIMIT).unwrap();
        call.record.policy.as_mut().unwrap().result_retention_ms = 60_000;
        let call_key = format!("test:call:{}", call.call_id);
        backend.admit(call.clone()).await.unwrap();

        backend
            .cancel(CallSelector::CallId(call.call_id), cancel_request())
            .await
            .unwrap();

        assert_eq!(
            hash_field(&redis, &call_key, "result_retention").await,
            Some("60000000".to_owned())
        );
        assert_eq!(hash_field(&redis, &call_key, "expires_at").await, None);
        assert_eq!(
            backend
                .call(&call.call_id)
                .await
                .unwrap()
                .unwrap()
                .expires_at,
            None
        );
    }

    async fn completed_at_one_ms_retained_for_fifteen_minutes(backend: &RedisBackend) -> NewCall {
        let mut call = sample_call();
        call.record.policy.as_mut().unwrap().result_retention_ms = 900_000;
        backend.admit(call.clone()).await.unwrap();
        backend
            .cancel(CallSelector::CallId(call.call_id), cancel_request())
            .await
            .unwrap();
        call
    }

    const EXPIRED: i64 = 900_001_000;

    #[tokio::test]
    async fn under_injected_time_a_completed_call_does_not_expire_natively() {
        let redis = TestRedis::start().await;
        let (backend, _clock) = connect_at(&redis, 1_000).await;

        let call = completed_at_one_ms_retained_for_fifteen_minutes(&backend).await;

        let call_key = format!("test:call:{}", call.call_id);
        for key in [call_key.clone(), format!("{call_key}:result")] {
            assert_eq!(expire_time_millis(&redis, &key).await, -1, "{key}");
        }
    }

    #[tokio::test]
    async fn sweeping_calls_deletes_every_key_of_an_expired_call() {
        let redis = TestRedis::start().await;
        let (backend, clock) = connect_at(&redis, 1_000).await;
        completed_at_one_ms_retained_for_fifteen_minutes(&backend).await;
        clock.set(Ts::try_from(EXPIRED).unwrap()).unwrap();

        assert_eq!(backend.sweep(SweepKind::Calls, 10).await.unwrap(), 1);

        assert_eq!(stored_keys(&redis).await, Vec::<String>::new());
    }

    #[tokio::test]
    async fn sweeping_calls_removes_the_span_id_each_attempt_was_dispatched_with() {
        let redis = TestRedis::start().await;
        let (backend, clock) = connect_at(&redis, 1_000).await;
        let mut call = sample_call();
        call.record.policy.as_mut().unwrap().result_retention_ms = 900_000;
        let attempt = run_call(&redis, &backend, &call).await;
        let call_key = format!("test:call:{}", call.call_id);
        assert!(
            hash_field(&redis, &call_key, "dsp::1").await.is_some(),
            "the dispatch stored the span id of its attempt"
        );
        backend
            .complete(
                &attempt,
                AttemptResult::Ok {
                    result: Bytes::from_static(b"done"),
                },
                Next::Final,
            )
            .await
            .unwrap();
        clock.set(Ts::try_from(EXPIRED).unwrap()).unwrap();

        assert_eq!(backend.sweep(SweepKind::Calls, 10).await.unwrap(), 1);

        assert_eq!(hash_field(&redis, &call_key, "dsp::1").await, None);
        assert!(
            !stored_keys(&redis).await.contains(&call_key),
            "no field of the swept call is left"
        );
    }

    #[tokio::test]
    async fn sweeping_results_deletes_only_the_stored_results_of_expired_calls() {
        let redis = TestRedis::start().await;
        let (backend, clock) = connect_at(&redis, 1_000).await;
        let call = completed_at_one_ms_retained_for_fifteen_minutes(&backend).await;
        let call_key = format!("test:call:{}", call.call_id);
        clock.set(Ts::try_from(EXPIRED).unwrap()).unwrap();

        assert_eq!(backend.sweep(SweepKind::Results, 10).await.unwrap(), 1);
        assert_eq!(backend.sweep(SweepKind::Results, 10).await.unwrap(), 0);

        assert!(!key_exists(&redis, &format!("{call_key}:result")).await);
        assert!(key_exists(&redis, &call_key).await);
        assert_eq!(scored(&redis, "test:results:expiry").await, []);
        assert_eq!(
            scored(&redis, "test:calls:expiry").await,
            [(call.call_id.to_string(), EXPIRED)]
        );
        assert_eq!(backend.sweep(SweepKind::Calls, 10).await.unwrap(), 1);
        assert_eq!(stored_keys(&redis).await, Vec::<String>::new());
    }

    #[tokio::test]
    async fn admitting_the_id_of_an_expired_call_starts_a_new_call_without_its_old_keys() {
        let redis = TestRedis::start().await;
        let (backend, clock) = connect_at(&redis, 1_000).await;
        let call = completed_at_one_ms_retained_for_fifteen_minutes(&backend).await;
        let call_key = format!("test:call:{}", call.call_id);
        clock.set(Ts::try_from(EXPIRED).unwrap()).unwrap();

        backend.admit(call.clone()).await.unwrap();

        assert!(!key_exists(&redis, &format!("{call_key}:result")).await);
        for index in [
            "test:calls:done",
            "test:calls:expiry",
            "test:results:expiry",
        ] {
            assert_eq!(scored(&redis, index).await, [], "{index}");
        }
        for field in ["outcome", "br::outcome", "expires_at", "cancel"] {
            assert_eq!(hash_field(&redis, &call_key, field).await, None, "{field}");
        }
        assert_eq!(
            hash_field(&redis, &call_key, "state").await.as_deref(),
            Some("ADMITTED")
        );
    }

    #[tokio::test]
    async fn register_and_renew_index_the_registration_for_the_registrations_sweep() {
        let redis = TestRedis::start().await;
        let (backend, clock) = connect_at(&redis, 1_000).await;
        let r = registration("blue");

        backend.register(r.clone()).await.unwrap();

        assert_eq!(
            scored(&redis, "test:regs:expiry").await,
            [(r.reg_id.to_string(), 30_001_000)]
        );
        assert_eq!(
            text_hash(&redis, "test:regs:membership").await,
            BTreeMap::from([(
                r.reg_id.to_string(),
                r#"["blue",["acme.orders.v1.Orders\/Create"]]"#.to_owned()
            )])
        );
        clock.advance(Duration::from_secs(10)).unwrap();
        backend
            .renew(
                &r.session_id,
                &[RegRenewal {
                    reg_id: r.reg_id,
                    advertised_credits: 2,
                }],
            )
            .await
            .unwrap();
        assert_eq!(
            scored(&redis, "test:regs:expiry").await,
            [(r.reg_id.to_string(), 40_001_000)]
        );
    }

    #[tokio::test]
    async fn sweeping_registrations_deletes_every_key_of_an_expired_one_and_announces_it() {
        let redis = TestRedis::start().await;
        let (backend, clock) = connect_at(&redis, 1_000).await;
        let expired = registration("blue");
        backend.register(expired.clone()).await.unwrap();
        let mut membership = backend.subscribe(&[Channel::Membership]).await.unwrap();
        clock.advance(Duration::from_secs(30)).unwrap();

        assert_eq!(
            backend.sweep(SweepKind::Registrations, 10).await.unwrap(),
            1
        );

        assert_eq!(stored_keys(&redis).await, Vec::<String>::new());
        assert_eq!(
            next_event(&mut membership).await,
            Event::MembershipChanged { op: create() }
        );
    }

    #[tokio::test]
    async fn a_registration_its_native_expiry_deleted_is_still_swept_and_announced() {
        let redis = TestRedis::start().await;
        let (backend, clock) = connect_at(&redis, 1_000).await;
        let expired = registration("blue");
        backend.register(expired.clone()).await.unwrap();
        redis
            .admin()
            .await
            .del::<_, ()>(format!("test:reg:{}", expired.reg_id))
            .await
            .unwrap();
        let mut membership = backend.subscribe(&[Channel::Membership]).await.unwrap();
        clock.advance(Duration::from_secs(30)).unwrap();

        assert_eq!(
            backend.sweep(SweepKind::Registrations, 10).await.unwrap(),
            1
        );

        assert_eq!(stored_keys(&redis).await, Vec::<String>::new());
        assert_eq!(
            next_event(&mut membership).await,
            Event::MembershipChanged { op: create() }
        );
    }

    #[tokio::test]
    async fn sweeping_nodes_deletes_a_dead_node_and_leaves_its_node_lease_entry_to_the_reaper() {
        let redis = TestRedis::start().await;
        let (backend, clock) = connect_at(&redis, 1_000).await;
        backend
            .node_heartbeat(&node_info(), Duration::from_secs(15))
            .await
            .unwrap();
        clock.advance(Duration::from_secs(15)).unwrap();

        assert_eq!(backend.sweep(SweepKind::Nodes, 10).await.unwrap(), 1);

        assert_eq!(stored_keys(&redis).await, ["test:exp:NodeLease"]);
    }

    /// A call that waits for a responder until five seconds after the clock's now, as the build before the index of
    /// an op's waiting calls wrote it: the `Wait` entry and the call, and no member of the op's waiting index.
    async fn waiting_as_an_earlier_build_wrote_it(
        redis: &TestRedis,
        backend: &RedisBackend,
        clock: &ManualClock,
    ) -> NewCall {
        let mut call = sample_call();
        call.deadline = Ts::try_from(4_000_000_000_000_000).unwrap();
        backend.admit(call.clone()).await.unwrap();
        let until = Ts::try_from(clock.now().unix_micros() + 5_000_000).unwrap();
        backend.wait(&call.call_id, until, None).await.unwrap();
        let removed: i64 = redis
            .admin()
            .await
            .zrem(WAITING_INDEX, call.call_id.to_string())
            .await
            .unwrap();
        assert_eq!(removed, 1);
        assert_eq!(scored(redis, WAITING_INDEX).await, []);
        call
    }

    async fn claimed_wait_entry_of(backend: &RedisBackend, call: &NewCall) {
        let claimed = backend
            .claim_expired(ExpiryKind::Wait, 10, Duration::from_secs(30))
            .await
            .unwrap();
        assert_eq!(
            claimed
                .iter()
                .map(|entry| (entry.kind(), entry.subject().clone()))
                .collect::<Vec<_>>(),
            [(
                ExpiryKind::Wait,
                ostrel_backend::types::ExpirySubject::Call(call.call_id)
            )],
            "the Wait reaper claims the entry of the call the index never held"
        );
    }

    #[tokio::test]
    async fn a_waiting_call_written_before_the_waiting_index_is_dispatched_by_its_wait_reaper_once_a_group_serves_its_op()
     {
        let redis = TestRedis::start().await;
        let (backend, clock) = connect_at(&redis, 5_000_000).await;
        let call = waiting_as_an_earlier_build_wrote_it(&redis, &backend, &clock).await;
        let wake_found = backend
            .calls(
                CallFilter {
                    op: Some(create()),
                    state: Some(StateFilter::Is(CallState::Waiting)),
                    ..CallFilter::default()
                },
                Page {
                    after: None,
                    limit: NonZeroU32::new(100).unwrap(),
                },
            )
            .await
            .unwrap();
        assert_eq!(
            wake_found.items,
            [],
            "the registration's wake does not find it"
        );
        backend.register(registration("default")).await.unwrap();
        clock.advance(Duration::from_secs(5)).unwrap();
        claimed_wait_entry_of(&backend, &call).await;

        let queue_expires_at = Ts::try_from(clock.now().unix_micros() + 10_000_000).unwrap();
        let dispatched = backend
            .dispatch(&call.call_id, to_default(queue_expires_at))
            .await
            .unwrap();

        assert!(
            matches!(dispatched, Transition::Applied(_)),
            "{dispatched:?}"
        );
        let record = backend.call(&call.call_id).await.unwrap().unwrap();
        assert_eq!(record.state, CallState::Queued);
        assert_eq!(scored(&redis, "test:exp:Wait").await, []);
        assert_eq!(scored(&redis, WAITING_INDEX).await, []);
    }

    #[tokio::test]
    async fn a_waiting_call_written_before_the_waiting_index_ends_no_responders_at_its_wait_through_its_wait_reaper()
     {
        let redis = TestRedis::start().await;
        let (backend, clock) = connect_at(&redis, 5_000_000).await;
        let call = waiting_as_an_earlier_build_wrote_it(&redis, &backend, &clock).await;
        clock.advance(Duration::from_secs(5)).unwrap();
        claimed_wait_entry_of(&backend, &call).await;

        let resolved = backend
            .resolve(Resolve {
                reason: ResolveReason::WaitExpired,
                target: ResolveTarget::Call(call.call_id),
                next: Next::Final,
            })
            .await
            .unwrap();

        let Transition::Applied(moved) = resolved else {
            panic!("expected the wait expiry to apply, got {resolved:?}");
        };
        assert_eq!(
            (moved.call.left, moved.call.entered),
            (CallState::Waiting, CallState::Completed)
        );
        assert_eq!(
            moved.call.outcome.map(|outcome| outcome.code),
            Some(i32::from(OutcomeCode::NoResponders))
        );
        assert_eq!(scored(&redis, "test:exp:Wait").await, []);
    }
}

fn idempotent_sample() -> NewCall {
    let mut call = sample_call();
    "order-17".clone_into(&mut call.record.idempotency_key);
    call.record.policy.as_mut().unwrap().idempotency = Some(
        ostrel_proto::ostrel::internal::v1::policy_snapshot::Idempotency {
            source: Some(
                ostrel_proto::ostrel::internal::v1::policy_snapshot::idempotency::Source::KeyHeader(
                    true,
                ),
            ),
            window_ms: 3_600_000,
            scope: String::new(),
            max_cached_result_bytes: 256,
        },
    );
    call.dedup = Some(ostrel_backend::types::DedupSpec::of(
        "tenant:acme",
        "order-17",
        [7; 32],
    ));
    call
}

#[tokio::test]
async fn an_in_flight_record_whose_call_record_is_missing_is_treated_absent() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let lost = idempotent_sample();
    backend.admit(lost.clone()).await.unwrap();
    let _deleted: i64 = redis
        .admin()
        .await
        .del(format!("{PREFIX}call:{}", lost.call_id))
        .await
        .unwrap();
    let successor = idempotent_sample();

    let record = backend
        .dedup_record(&successor.op, "tenant:acme", "order-17")
        .await
        .unwrap();
    let admission = backend.admit(successor.clone()).await.unwrap();

    assert_eq!(record, None);
    assert_eq!(
        admission,
        Admission::Admitted {
            call_id: successor.call_id,
            made: Made::New
        }
    );
    assert_eq!(
        backend
            .dedup_record(&successor.op, "tenant:acme", "order-17")
            .await
            .unwrap()
            .map(|record| record.call_id),
        Some(successor.call_id)
    );
}

#[tokio::test]
async fn cancelling_by_the_key_of_a_lost_call_finds_no_call() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let lost = idempotent_sample();
    backend.admit(lost.clone()).await.unwrap();
    let _deleted: i64 = redis
        .admin()
        .await
        .del(format!("{PREFIX}call:{}", lost.call_id))
        .await
        .unwrap();

    let cancelled = backend
        .cancel(
            CallSelector::IdempotencyKey {
                op: lost.op.clone(),
                scope: "tenant:acme".to_owned(),
                key: "order-17".to_owned(),
            },
            CancelRequest {
                reason: "stop".to_owned(),
                by: "client-a".to_owned(),
            },
        )
        .await
        .unwrap();

    assert_eq!(cancelled, CancelResult::NotFound);
}

fn retryable_failure() -> AttemptResult {
    AttemptResult::Failed {
        detail: "boom".to_owned(),
        detail_code: "BOOM".to_owned(),
    }
}

#[tokio::test]
async fn a_retry_stores_the_next_attempt_the_counters_and_a_retry_due_entry_of_the_branch() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let call = sample_call();
    let attempt = run_call(&redis, &backend, &call).await;
    let retry_at = Ts::try_from(redis_time_micros(&redis).await + 2_000_000).unwrap();

    backend
        .complete(&attempt, retryable_failure(), Next::RetryAt(retry_at))
        .await
        .unwrap();

    let call_key = format!("test:call:{}", call.call_id);
    let field = |name: &'static str| hash_field(&redis, &call_key, name);
    assert_eq!(field("state").await.as_deref(), Some("BACKOFF"));
    assert_eq!(field("br::current_attempt").await.as_deref(), Some("2"));
    assert_eq!(field("br::retries").await.as_deref(), Some("1"));
    assert_eq!(field("br::redeliveries").await.as_deref(), Some("0"));
    assert_eq!(field("br::begun").await.as_deref(), Some("1"));
    assert_eq!(
        scored(&redis, "test:exp:RetryDue").await,
        [(format!("{}|", call.call_id), retry_at.unix_micros())],
        "the entry names the call's branch, empty for a unicast call, and is due at the retry"
    );
    assert_eq!(scored(&redis, "test:exp:AttemptLease").await, []);
}

#[tokio::test]
async fn a_redelivery_queues_the_next_attempt_and_the_dispatch_that_follows_a_retry_removes_the_entry()
 {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let call = sample_call();
    let attempt = run_call(&redis, &backend, &call).await;
    let queue_expires_at = Ts::try_from(redis_time_micros(&redis).await + 10_000_000).unwrap();

    backend
        .complete(
            &attempt,
            retryable_failure(),
            Next::Redeliver {
                span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
                queue_expires_at,
            },
        )
        .await
        .unwrap();

    let call_key = format!("test:call:{}", call.call_id);
    assert_eq!(
        hash_field(&redis, &call_key, "state").await.as_deref(),
        Some("QUEUED")
    );
    assert_eq!(
        hash_field(&redis, &call_key, "br::redeliveries")
            .await
            .as_deref(),
        Some("1")
    );
    let queued = scored(&redis, QUEUE).await;
    let [(inv_id, _)] = queued.as_slice() else {
        panic!("expected one queued invocation, got {queued:?}");
    };
    assert_eq!(
        hash_field(&redis, &format!("test:inv:{inv_id}"), "attempt")
            .await
            .as_deref(),
        Some("2")
    );
    assert_eq!(
        scored(&redis, "test:exp:Queue").await,
        [(
            format!("{}||2", call.call_id),
            queue_expires_at.unix_micros()
        )]
    );
}

/// The attempt record of `call` as the scripts before the retry continuations wrote it: no `accepted_final` and no
/// `accepted_led_to`.
async fn age_attempt_record(redis: &TestRedis, call: &NewCall, attempt: u32) {
    let key = format!("test:call:{}", call.call_id);
    let field = format!("att::{attempt}");
    let json = hash_field(redis, &key, &field).await.unwrap();
    let mut record: serde_json::Value = serde_json::from_str(&json).unwrap();
    for kept_since in ["accepted_final", "accepted_led_to"] {
        assert!(
            record.as_object_mut().unwrap().remove(kept_since).is_some(),
            "a result accepted by this build keeps {kept_since}"
        );
    }
    let _: () = redis
        .admin()
        .await
        .hset(&key, &field, record.to_string())
        .await
        .unwrap();
}

#[tokio::test]
async fn an_attempt_stored_without_an_owning_client_is_held_by_its_own_session_only() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let call = sample_call();
    let r = registration("default");
    backend.register(r.clone()).await.unwrap();
    backend.admit(call.clone()).await.unwrap();
    let queue_expires_at = Ts::try_from(redis_time_micros(&redis).await + 10_000_000).unwrap();
    backend
        .dispatch(&call.call_id, to_default(queue_expires_at))
        .await
        .unwrap();
    let attempt_ref = backend
        .claim_invocations(claim_of(&r, "claim-of-the-call", 1))
        .await
        .unwrap()
        .pop()
        .unwrap()
        .attempt_ref;
    let key = format!("test:call:{}", call.call_id);
    let json = hash_field(&redis, &key, "att::1").await.unwrap();
    let mut record: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(
        record["client"], "client-a",
        "a claim records the owning client"
    );
    record.as_object_mut().unwrap().remove("client");
    let _: () = redis
        .admin()
        .await
        .hset(&key, "att::1", record.to_string())
        .await
        .unwrap();
    let heartbeat = |session: &str, node_id| AttemptProgress {
        attempt_ref: attempt_ref.clone(),
        session_id: SessionId::try_from(session).unwrap(),
        node_id,
        lease_ttl: Duration::from_secs(30),
        progress: None,
    };

    let owner = backend
        .progress(&[heartbeat("s1", r.node_id)])
        .await
        .unwrap();
    backend.deregister(&r.reg_id).await.unwrap();
    let resumed_on = NodeId::generate();
    backend
        .register(Registration {
            session_id: SessionId::try_from("resumed").unwrap(),
            node_id: resumed_on,
            ..r.clone()
        })
        .await
        .unwrap();
    let resumed = backend
        .progress(&[heartbeat("resumed", resumed_on)])
        .await
        .unwrap();
    let own_session_again = backend
        .progress(&[heartbeat("s1", r.node_id)])
        .await
        .unwrap();

    assert_eq!(owner, vec![AttemptState::Running]);
    assert_eq!(
        resumed,
        vec![AttemptState::Gone],
        "no registration rehomes an attempt that records no owner"
    );
    assert_eq!(own_session_again, vec![AttemptState::Running]);
}

#[tokio::test]
async fn a_result_accepted_before_the_retry_continuations_replays_as_final() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let mut call = sample_call();
    call.record.policy.as_mut().unwrap().result_retention_ms = 900_000;
    let attempt = run_call(&redis, &backend, &call).await;
    let ok = || AttemptResult::Ok {
        result: Bytes::from_static(b"order 42"),
    };
    backend.complete(&attempt, ok(), Next::Final).await.unwrap();
    age_attempt_record(&redis, &call, 1).await;

    let replay = backend.complete(&attempt, ok(), Next::Final).await.unwrap();

    let Completion::Accepted { is_final, moved } = replay else {
        panic!("an exact replay is accepted again: {replay:?}");
    };
    assert!(
        is_final,
        "a result accepted by the old scripts made its call final"
    );
    assert_eq!(moved.made, Made::Replay);
    assert_eq!(
        moved.call.led_to,
        LedTo::Nothing,
        "an answer kept without what it led to counts nothing, and is never refused"
    );
}

#[tokio::test]
async fn a_retry_and_a_redelivery_of_a_call_written_by_an_earlier_build_name_what_they_led_to() {
    for redeliver in [false, true] {
        let redis = TestRedis::start().await;
        let backend = connect(&redis).await;
        let call = sample_call();
        let attempt = run_call(&redis, &backend, &call).await;
        let key = format!("test:call:{}", call.call_id);
        for field in ["pattern", "br::begun", "br::retries", "br::redeliveries"] {
            let removed: i64 = redis.admin().await.hdel(&key, field).await.unwrap();
            assert_eq!(removed, 1, "this build writes {field}");
        }
        let at = Ts::try_from(redis_time_micros(&redis).await + 2_000_000).unwrap();
        let next = if redeliver {
            Next::Redeliver {
                span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
                queue_expires_at: at,
            }
        } else {
            Next::RetryAt(at)
        };

        let completion = backend
            .complete(&attempt, retryable_failure(), next)
            .await
            .unwrap();

        let Completion::Accepted { moved, .. } = completion else {
            panic!("expected the result to be accepted, got {completion:?}");
        };
        let expected = if redeliver {
            LedTo::Redelivery {
                group: "default".parse().unwrap(),
            }
        } else {
            LedTo::Retry {
                outcome: Outcome {
                    code: OutcomeCode::ResponderFailed.into(),
                    executed: Executed::Unknown.into(),
                    detail: "boom".to_owned(),
                    detail_code: "BOOM".to_owned(),
                    ..Outcome::default()
                },
            }
        };
        assert_eq!(moved.call.led_to, expected);
    }
}

#[tokio::test]
async fn a_call_dispatched_before_the_retry_continuations_counts_its_attempts_as_it_did() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let call = sample_call();
    let attempt = run_call(&redis, &backend, &call).await;
    let key = format!("test:call:{}", call.call_id);
    let _: () = redis.admin().await.hdel(&key, "br::begun").await.unwrap();
    let retry_at = Ts::try_from(redis_time_micros(&redis).await + 2_000_000).unwrap();

    backend
        .complete(&attempt, retryable_failure(), Next::RetryAt(retry_at))
        .await
        .unwrap();
    let cancelled = backend
        .cancel(
            CallSelector::CallId(call.call_id),
            CancelRequest {
                reason: "stop".to_owned(),
                by: "client-a".to_owned(),
            },
        )
        .await
        .unwrap();

    let CancelResult::Finished { outcome, .. } = cancelled else {
        panic!("a call in BACKOFF with no live attempt is finished by a cancel: {cancelled:?}");
    };
    assert_eq!(
        outcome.attempts, 1,
        "one attempt was made: the retry was never dispatched"
    );
}

#[tokio::test]
async fn a_call_queued_before_the_retry_continuations_completes_with_the_attempts_it_dispatched() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let mut call = sample_call();
    call.record.policy.as_mut().unwrap().result_retention_ms = 900_000;
    let attempt = run_call(&redis, &backend, &call).await;
    let key = format!("test:call:{}", call.call_id);
    let _: () = redis.admin().await.hdel(&key, "br::begun").await.unwrap();

    backend
        .complete(
            &attempt,
            AttemptResult::Ok {
                result: Bytes::from_static(b"done"),
            },
            Next::Final,
        )
        .await
        .unwrap();

    let record = backend.call(&call.call_id).await.unwrap().unwrap();
    assert_eq!(record.outcome.map(|outcome| outcome.attempts), Some(1));
}

#[tokio::test]
async fn an_invocation_queued_before_the_retry_continuations_is_claimed_by_any_session() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let call = sample_call();
    let r = registration("default");
    backend.register(r.clone()).await.unwrap();
    backend.admit(call.clone()).await.unwrap();
    let queue_expires_at = Ts::try_from(redis_time_micros(&redis).await + 10_000_000).unwrap();
    backend
        .dispatch(&call.call_id, to_default(queue_expires_at))
        .await
        .unwrap();
    let queued = scored(&redis, QUEUE).await;
    let [(inv_id, _)] = queued.as_slice() else {
        panic!("expected one queued invocation, got {queued:?}");
    };
    let _: () = redis
        .admin()
        .await
        .hdel(format!("test:inv:{inv_id}"), "avoid_session")
        .await
        .unwrap();

    let claimed = backend
        .claim_invocations(claim_of(&r, "claim-of-an-old-invocation", 1))
        .await
        .unwrap();

    assert_eq!(claimed.len(), 1);
}

#[tokio::test]
async fn stale_entries_count_against_the_bound_and_are_deleted_where_the_claim_passes_them() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let r = registration("default");
    backend.register(r.clone()).await.unwrap();
    let mut admin = redis.admin().await;
    for ghost in 1..=300 {
        let _: () = admin
            .zadd(QUEUE, format!("ghost-{ghost:03}"), ghost)
            .await
            .unwrap();
    }
    let real = limited_call(1);
    queue_for_default(&redis, &backend, &real).await;

    let first = backend
        .claim_invocations(claim_of(&r, "claim-1", 1))
        .await
        .unwrap();
    let left_after_first = scored(&redis, QUEUE).await.len();
    let second = backend
        .claim_invocations(claim_of(&r, "claim-2", 1))
        .await
        .unwrap();

    assert_eq!(
        (
            first.invocations.len(),
            first.stopped_at_bound,
            left_after_first
        ),
        (0, true, 45),
        "256 stale entries are deleted and the claim stops; 44 and the real invocation are left"
    );
    assert_eq!(
        (second.invocations.len(), second.stopped_at_bound),
        (1, false),
        "the next claim deletes the 44 left and takes the invocation"
    );
    assert_eq!(scored(&redis, QUEUE).await.len(), 0);
}

const GINFLIGHT: &str = "test:ginflight:acme.orders.v1.Orders/Create:default";

fn limited_call(limit: u32) -> NewCall {
    let mut call = sample_call();
    call.record.policy.as_mut().unwrap().group_max_in_flight = Some(
        ostrel_proto::ostrel::internal::v1::policy_snapshot::GroupLimits {
            default_limit: Some(limit),
            per_group: std::collections::HashMap::new(),
        },
    );
    call
}

async fn queue_for_default(redis: &TestRedis, backend: &RedisBackend, call: &NewCall) {
    backend.admit(call.clone()).await.unwrap();
    let queue_expires_at = Ts::try_from(redis_time_micros(redis).await + 10_000_000).unwrap();
    backend
        .dispatch(&call.call_id, to_default(queue_expires_at))
        .await
        .unwrap();
}

#[tokio::test]
async fn a_claimed_attempt_is_a_member_of_its_groups_set_scored_by_its_lease_until_it_ends() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let call = limited_call(2);
    let attempt = run_call(&redis, &backend, &call).await;
    let lease_expires_at = scored(&redis, "test:exp:AttemptLease").await[0].1;
    let member = format!("{}||1", call.call_id);

    assert_eq!(
        scored(&redis, GINFLIGHT).await,
        [(member, lease_expires_at)],
        "the attempt is in the set of its op and group, scored by the end of its lease"
    );
    assert_eq!(
        hash_field(
            &redis,
            &format!("test:call:{}", call.call_id),
            "group_limits"
        )
        .await
        .as_deref(),
        Some(r#"{"d":2}"#)
    );

    backend
        .complete(
            &attempt,
            AttemptResult::Ok {
                result: Bytes::from_static(b"done"),
            },
            Next::Final,
        )
        .await
        .unwrap();

    assert_eq!(scored(&redis, GINFLIGHT).await, [], "its end took it out");
}

#[tokio::test]
async fn a_call_admitted_before_group_limits_were_kept_is_not_limited() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let r = registration("default");
    backend.register(r.clone()).await.unwrap();
    let limited = limited_call(1);
    let old = limited_call(1);
    queue_for_default(&redis, &backend, &limited).await;
    queue_for_default(&redis, &backend, &old).await;
    let _: () = redis
        .admin()
        .await
        .hdel(format!("test:call:{}", old.call_id), "group_limits")
        .await
        .unwrap();

    let claimed = backend
        .claim_invocations(claim_of(&r, "claim-of-both", 5))
        .await
        .unwrap();

    assert_eq!(
        claimed.len(),
        2,
        "the call without the field was written by scripts that kept no limit, and runs as unlimited"
    );
}

#[tokio::test]
async fn a_member_whose_call_is_gone_or_ended_does_not_count_and_is_removed_by_the_next_claim() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let r = registration("default");
    backend.register(r.clone()).await.unwrap();
    let ended = limited_call(1);
    let attempt = run_call(&redis, &backend, &ended).await;
    backend
        .complete(
            &attempt,
            AttemptResult::Ok {
                result: Bytes::from_static(b"done"),
            },
            Next::Final,
        )
        .await
        .unwrap();
    let far = redis_time_micros(&redis).await + 3_600_000_000;
    let mut admin = redis.admin().await;
    for member in [
        format!("{}||1", ended.call_id),
        "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f||1".to_owned(),
    ] {
        let _: () = admin.zadd(GINFLIGHT, member, far).await.unwrap();
    }
    let next = limited_call(1);
    queue_for_default(&redis, &backend, &next).await;

    let claimed = backend
        .claim_invocations(claim_of(&r, "claim-after-the-stale", 5))
        .await
        .unwrap();

    assert_eq!(
        claimed.len(),
        1,
        "the members of a call that is terminal and of a call that is gone fill no place"
    );
    assert_eq!(
        scored(&redis, GINFLIGHT).await.len(),
        1,
        "and only the attempt that was just claimed is left in the set"
    );
}

#[tokio::test]
async fn members_counts_the_attempts_of_a_group_by_their_leases_and_reads_no_call_for_it() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    backend.register(registration("default")).await.unwrap();
    let now = redis_time_micros(&redis).await;
    let mut admin = redis.admin().await;
    for (member, score) in [
        (
            "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f||1",
            now + 3_600_000_000,
        ),
        (
            "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e70||1",
            now + 3_600_000_001,
        ),
        ("c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e71||1", now - 1),
    ] {
        let _: () = admin.zadd(GINFLIGHT, member, score).await.unwrap();
    }

    let members = backend.members(&create()).await.unwrap();

    assert_eq!(
        members
            .iter()
            .map(|info| (info.group.as_str(), info.running_attempts))
            .collect::<Vec<_>>(),
        [("default", 2)],
        "the members whose lease has not passed are counted from the set alone, whatever their calls hold, and a \
         member past its lease is not"
    );
}

#[tokio::test]
async fn a_renewal_moves_the_score_of_the_member_to_the_new_end_of_the_lease() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let call = limited_call(1);
    let attempt = run_call(&redis, &backend, &call).await;
    let member = format!("{}||1", call.call_id);
    let lease_expires_at = scored(&redis, GINFLIGHT).await[0].1;
    let renewed_for = Duration::from_secs(60);

    backend
        .progress(&[AttemptProgress {
            attempt_ref: attempt,
            session_id: SessionId::try_from("s1").unwrap(),
            node_id: NodeId::generate(),
            lease_ttl: renewed_for,
            progress: None,
        }])
        .await
        .unwrap();
    let renewed = scored(&redis, GINFLIGHT).await;

    assert_eq!(renewed.len(), 1);
    assert_eq!(renewed[0].0, member);
    assert!(
        renewed[0].1 > lease_expires_at,
        "a renewal moves the score of the member to the new end of the lease: {renewed:?}"
    );
}

#[tokio::test]
async fn a_unicast_call_is_stored_with_no_field_of_a_broadcast_and_is_read_whole() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let r = registration("default");
    backend.register(r.clone()).await.unwrap();
    let call = sample_call();
    let call_key = format!("test:call:{}", call.call_id);
    backend.admit(call.clone()).await.unwrap();
    let queue_expires_at = Ts::try_from(redis_time_micros(&redis).await + 10_000_000).unwrap();
    backend
        .dispatch(&call.call_id, to_default(queue_expires_at))
        .await
        .unwrap();
    let claimed = backend
        .claim_invocations(claim_of(&r, "claim-1", 1))
        .await
        .unwrap();
    let [invocation] = claimed.as_slice() else {
        panic!("expected one invocation, got {claimed:?}");
    };
    let record = backend.call(&call.call_id).await.unwrap().unwrap();
    backend
        .complete(
            &invocation.attempt_ref,
            AttemptResult::Ok {
                result: Bytes::from_static(b"done"),
            },
            Next::Final,
        )
        .await
        .unwrap();

    let fields = hash_fields(&redis, &call_key).await;

    for new in [
        "dispatch",
        "branches",
        "collect",
        "decided",
        "br::payload",
        "br::size",
    ] {
        assert!(
            !fields.iter().any(|field| field == new),
            "a unicast call stores no {new}: {fields:?}"
        );
    }
    assert_eq!(
        (
            record.collect,
            record.decided_outcome,
            record.branches.len()
        ),
        (None, None, 1)
    );
}

#[cfg(feature = "test-clock")]
mod injected_time_of_several_clocks {
    use std::sync::Arc;

    use ostrel_backend::{Backend as _, ManualClock};
    use ostrel_proto::identifiers::Ts;

    use super::PREFIX;
    use crate::RedisBackend;
    use crate::test_support::TestRedis;

    fn ts(unix_micros: i64) -> Ts {
        Ts::try_from(unix_micros).unwrap()
    }

    async fn backend_at(
        redis: &TestRedis,
        prefix: &str,
        unix_micros: i64,
    ) -> (RedisBackend, Arc<ManualClock>) {
        let clock = Arc::new(ManualClock::new(ts(unix_micros)));
        let backend = RedisBackend::connect_with_clock(redis.settings(prefix), Arc::clone(&clock))
            .await
            .unwrap();
        (backend, clock)
    }

    #[tokio::test]
    async fn a_script_given_a_time_behind_the_latest_one_given_runs_at_the_latest() {
        let redis = TestRedis::start().await;
        let (ahead, _ahead_clock) = backend_at(&redis, PREFIX, 9_000_000).await;
        let (behind, _behind_clock) = backend_at(&redis, PREFIX, 5_000_000).await;

        let first = ahead.now().await.unwrap();
        let second = behind.now().await.unwrap();

        assert_eq!((first, second), (ts(9_000_000), ts(9_000_000)));
    }

    #[tokio::test]
    async fn a_script_given_a_time_beyond_the_latest_one_given_runs_at_its_own() {
        let redis = TestRedis::start().await;
        let (ahead, _ahead_clock) = backend_at(&redis, PREFIX, 9_000_000).await;
        let (behind, behind_clock) = backend_at(&redis, PREFIX, 5_000_000).await;
        ahead.now().await.unwrap();

        behind_clock.set(ts(12_000_000)).unwrap();
        let overtaking = behind.now().await.unwrap();
        let overtaken = ahead.now().await.unwrap();

        assert_eq!((overtaking, overtaken), (ts(12_000_000), ts(12_000_000)));
    }

    #[tokio::test]
    async fn the_latest_time_given_is_kept_apart_for_each_key_prefix() {
        let redis = TestRedis::start().await;
        let (ahead, _ahead_clock) = backend_at(&redis, PREFIX, 9_000_000).await;
        let (elsewhere, _elsewhere_clock) = backend_at(&redis, "other:", 5_000_000).await;
        ahead.now().await.unwrap();

        assert_eq!(elsewhere.now().await.unwrap(), ts(5_000_000));
    }

    /// The burst of a rate quota is spent in the order the Backend applies the calls, whatever time each caller
    /// read before: a call that read an earlier time and is applied later is told to wait as long as one that
    /// read the latest.
    #[tokio::test]
    async fn a_throttled_call_that_read_an_earlier_time_is_told_the_wait_of_the_latest_time() {
        use ostrel_backend::types::{Admission, NewCall};

        use crate::test_support::sample_call;

        let redis = TestRedis::start().await;
        let (ahead, _ahead_clock) = backend_at(&redis, PREFIX, 9_000_000).await;
        let (behind, _behind_clock) = backend_at(&redis, PREFIX, 8_999_900).await;
        let spending = NewCall {
            quotas: vec![one_per_second()],
            ..sample_call()
        };
        let refused = NewCall {
            quotas: vec![one_per_second()],
            ..sample_call()
        };
        assert!(matches!(
            ahead.admit(spending).await.unwrap(),
            Admission::Admitted { .. }
        ));

        let throttled = behind.admit(refused).await.unwrap();

        assert!(
            matches!(
                throttled,
                Admission::Throttled { retry_after, .. }
                    if retry_after == std::time::Duration::from_secs(1)
            ),
            "{throttled:?}"
        );
    }

    fn one_per_second() -> ostrel_backend::types::QuotaCheck {
        use ostrel_backend::types::QuotaCheck;

        QuotaCheck::Rate {
            name: "one-per-second".to_owned(),
            key_hash: [7; 32],
            rate_per_second: 1.0,
            burst: 1,
        }
    }
}

#[tokio::test]
async fn a_call_and_an_attempt_stored_without_span_ids_read_none_and_a_replayed_claim_invents_none()
{
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let call = sample_call();
    let r = registration("default");
    backend.register(r.clone()).await.unwrap();
    backend.admit(call.clone()).await.unwrap();
    let queue_expires_at = Ts::try_from(redis_time_micros(&redis).await + 10_000_000).unwrap();
    backend
        .dispatch(&call.call_id, to_default(queue_expires_at))
        .await
        .unwrap();
    let claim = claim_of(&r, "claim-of-the-call", 1);
    let claimed = backend.claim_invocations(claim.clone()).await.unwrap();
    let dispatched = ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN);
    assert_eq!(claimed[0].attempt_span_id, Some(dispatched));
    let stored = backend.call(&call.call_id).await.unwrap().unwrap();
    assert_eq!(stored.span_id, Some(call.span_id));
    assert_eq!(stored.branches[0].attempts[0].span_id, Some(dispatched));

    let key = format!("test:call:{}", call.call_id);
    let json = hash_field(&redis, &key, "att::1").await.unwrap();
    let mut record: serde_json::Value = serde_json::from_str(&json).unwrap();
    record.as_object_mut().unwrap().remove("span").unwrap();
    let mut admin = redis.admin().await;
    let _: () = admin
        .hset(&key, "att::1", record.to_string())
        .await
        .unwrap();
    let removed: i64 = admin.hdel(&key, "span").await.unwrap();
    assert_eq!(removed, 1);

    let before_span_ids = backend.call(&call.call_id).await.unwrap().unwrap();
    let replay = backend
        .claim_invocations(ClaimRequest { ..claim })
        .await
        .unwrap();

    assert_eq!(before_span_ids.span_id, None);
    assert_eq!(before_span_ids.branches[0].attempts[0].span_id, None);
    assert_eq!(
        replay.iter().map(|i| i.attempt_span_id).collect::<Vec<_>>(),
        vec![None],
        "a replay reads the stored attempt, which has no id, and takes none from the repeat"
    );

    let older = sample_call();
    backend.admit(older.clone()).await.unwrap();
    backend
        .dispatch(&older.call_id, to_default(queue_expires_at))
        .await
        .unwrap();
    let older_key = format!("test:call:{}", older.call_id);
    let removed: i64 = admin.hdel(&older_key, "dsp::1").await.unwrap();
    assert_eq!(removed, 1, "the dispatch stored the id of its attempt");

    let queued = backend.call(&older.call_id).await.unwrap().unwrap();
    let taken = backend
        .claim_invocations(claim_of(&r, "claim-of-the-older-call", 1))
        .await
        .unwrap();
    let started = backend.call(&older.call_id).await.unwrap().unwrap();

    assert_eq!(queued.branches[0].dispatched, Vec::new());
    assert_eq!(
        taken.iter().map(|i| i.attempt_span_id).collect::<Vec<_>>(),
        vec![None],
        "an invocation stored without the id of its attempt is claimed without one"
    );
    assert_eq!(started.branches[0].attempts[0].span_id, None);
}
