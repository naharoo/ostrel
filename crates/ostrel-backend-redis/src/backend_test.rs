use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;

use bytes::Bytes;
use ostrel_backend::conformance::call_every_method;
use ostrel_backend::types::{
    Admission, AppErrorBlob, AppendResult, AttemptProgress, AttemptState, CallFilter, CallSelector,
    CallState, CallSummary, CancelRequest, CancelResult, Capabilities, Claimed, ClusterCounts,
    Deregistration, DispatchedClaim, GroupInfo, LiveCallLook, LocalClaim, Made, NewCall, Page,
    Paged, ResolveReason, ResolveTarget, StateFilter, StreamDirection, StreamItem, StreamRef,
    Transition,
};
use ostrel_backend::{
    BackendError, LAYOUT_VERSION, LayoutCheckError, ManualClock, ShardableBackend, check_layout,
};
use ostrel_gateway_proto::identifiers::{AttemptNumber, CallId, GroupName};
use ostrel_gateway_proto::ostrel::gateway::v1::{ExchangePattern, Outcome, OutcomeCode};
use ostrel_values::NodeId;
use redis::AsyncCommands;

use super::*;
use crate::error::RedisBackendError;
use crate::scripts::ScriptName;
use crate::test_support::{CapturedLog, TestRedis, sample_call as sample_call_of_a_past_deadline};

const PREFIX: &str = "test:";

/// The sample call with a deadline far beyond the real time these tests run at, so that nothing dispatches it at
/// or past its deadline.
fn sample_call() -> NewCall {
    NewCall {
        timeout: Duration::from_secs(2_000_000_000),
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
async fn now_is_a_wall_clock_reading_of_redis() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;

    let now = backend.now().await.unwrap().unix_micros();

    crate::test_support::assert_is_a_wall_clock_reading(now);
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

    assert_eq!(backend.layout_version().await.unwrap(), Some(4));
    let stored: String = redis.admin().await.get("test:meta:layout").await.unwrap();
    assert_eq!(stored, "4");
}

#[tokio::test]
async fn migrate_is_idempotent() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;

    backend.migrate(LAYOUT_VERSION).await.unwrap();
    backend.migrate(LAYOUT_VERSION).await.unwrap();

    assert_eq!(backend.layout_version().await.unwrap(), Some(4));
    assert_eq!(stored_keys(&redis).await, ["test:meta:layout"]);
}

#[tokio::test]
async fn migrate_rejects_a_layout_this_node_does_not_support_and_writes_nothing() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    for to in [0, 1, 2, 3, 5] {
        let error = backend.migrate(to).await.unwrap_err();

        let BackendError::Invalid { detail } = &error else {
            panic!("expected an invalid request, got {error:?}");
        };
        assert_eq!(
            detail,
            &format!("cannot migrate to layout {to}: this node supports layout 4 only")
        );
    }
    assert_eq!(backend.layout_version().await.unwrap(), None);
}

#[tokio::test]
async fn migrate_moves_layout_three_to_layout_four_and_writes_nothing_else() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    redis
        .admin()
        .await
        .set::<_, _, ()>("test:meta:layout", "3")
        .await
        .unwrap();

    backend.migrate(LAYOUT_VERSION).await.unwrap();

    assert_eq!(backend.layout_version().await.unwrap(), Some(4));
    assert_eq!(
        check_layout(backend.layout_version().await.unwrap()),
        Ok(())
    );
    assert_eq!(stored_keys(&redis).await, ["test:meta:layout"]);
}

#[tokio::test]
async fn migrate_never_downgrades_a_newer_layout() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    redis
        .admin()
        .await
        .set::<_, _, ()>("test:meta:layout", "5")
        .await
        .unwrap();
    let error = backend.migrate(LAYOUT_VERSION).await.unwrap_err();

    let BackendError::Conflict { detail } = &error else {
        panic!("expected a conflict, got {error:?}");
    };
    assert_eq!(
        detail,
        "the backend layout 5 is newer than layout 4; a migration never downgrades"
    );
    assert_eq!(backend.layout_version().await.unwrap(), Some(5));
    assert_eq!(
        check_layout(backend.layout_version().await.unwrap()),
        Err(LayoutCheckError::Newer {
            found: 5,
            supported: 4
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

    assert_eq!(first.layout_version().await.unwrap(), Some(4));
    assert_eq!(second.layout_version().await.unwrap(), None);
}

#[tokio::test]
async fn no_method_fails_as_not_implemented() {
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
        "acquire_sampler",
        "release_sampler",
        "cluster_counts",
        "register",
        "renew",
        "deregister",
        "members",
        "registrations",
        "admit",
        "wait",
        "dispatch",
        "dispatch_and_claim",
        "claim_invocations",
        "complete",
        "resolve",
        "progress",
        "cancel",
        "call",
        "call_status",
        "calls",
        "result",
        "branch_results",
        "dedup_record",
        "grant",
        "stream_state",
        "append",
        "read",
        "streaming_calls_of",
        "claim_expired",
        "release_expired",
        "ack_expired",
        "sweep",
        "subscribe",
        "unsubscribe",
        "notify",
        "put_dek",
        "dek",
        "append_audit",
        "audit",
    ];

    let called = call_every_method(&backend).await;

    let not_implemented: Vec<&str> = called
        .iter()
        .filter_map(|call| {
            let BackendError::Internal { source } = call.result.as_ref().err()? else {
                return None;
            };
            let Some(RedisBackendError::NotImplemented { method }) =
                source.downcast_ref::<RedisBackendError>()
            else {
                return None;
            };
            Some(*method)
        })
        .collect();

    assert_eq!(not_implemented, Vec::<&str>::new());
    assert_eq!(called.len(), implemented.len());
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
        counts: None,
        lease_ends_at: None,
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
        sdk: None,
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
        .delete_contract(&orders(), Seq::from(1), &BTreeSet::new())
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
async fn acquire_sampler_stores_its_holder_and_the_end_of_its_lease_expiring_natively() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let holder = NodeId::generate();

    backend
        .acquire_sampler(&holder, Duration::from_secs(10))
        .await
        .unwrap();

    let stored = text_hash(&redis, "test:sampler").await;
    assert_eq!(stored.get("node"), Some(&holder.to_string()));
    let expires_at: i64 = stored["expires_at"].parse().unwrap();
    assert_eq!(stored.len(), 2);
    assert_eq!(
        expire_time_millis(&redis, "test:sampler").await,
        (expires_at + 999) / 1_000
    );

    backend.release_sampler(&holder).await.unwrap();
    assert_eq!(text_hash(&redis, "test:sampler").await, BTreeMap::new());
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
            ("claimed".to_owned(), "0".to_owned()),
            ("capacity".to_owned(), "4".to_owned()),
            ("client".to_owned(), "client-a".to_owned()),
            ("expires_at".to_owned(), expires_at.to_string()),
            ("group".to_owned(), "blue".to_owned()),
            ("labels".to_owned(), r#"{"zone":"a"}"#.to_owned()),
            ("lease_ttl".to_owned(), "30000000".to_owned()),
            ("sdk".to_owned(), String::new()),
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
                node: None,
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
        .claim_expired(
            ClaimId::generate(),
            ExpiryKind::NodeLease,
            10,
            Duration::from_secs(30),
        )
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
async fn the_records_of_a_claim_by_id_expire_natively_when_its_hold_ends() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    redis
        .admin()
        .await
        .zadd::<_, _, _, ()>("test:exp:NodeLease", NodeId::generate().to_string(), 1)
        .await
        .unwrap();
    let claim_id = ClaimId::try_from("reaper-1").unwrap();

    let claimed = backend
        .claim_expired(claim_id, ExpiryKind::NodeLease, 10, Duration::from_secs(30))
        .await
        .unwrap();

    assert_eq!(claimed.len(), 1);
    let claims = scored(&redis, "test:exp:claims:NodeLease").await;
    let [(listed, hidden_until)] = claims.as_slice() else {
        panic!("expected one live claim, got {claims:?}");
    };
    assert_eq!(listed, "reaper-1");
    for record in [
        "test:exp:claim:NodeLease:reaper-1",
        "test:exp:claimed:NodeLease:reaper-1",
    ] {
        assert_eq!(
            expire_time_millis(&redis, record).await,
            (hidden_until + 999) / 1_000,
            "{record} expires with the hold"
        );
    }
}

#[tokio::test]
async fn argument_errors_are_detailed() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;

    let no_batch = backend
        .claim_expired(
            ClaimId::generate(),
            ExpiryKind::NodeLease,
            0,
            Duration::from_secs(30),
        )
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
        .delete_contract(&orders(), Seq::ZERO, &BTreeSet::new())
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
        prefer: None,
        target: ostrel_backend::types::Target::Group {
            span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
            branch: ostrel_gateway_proto::identifiers::Branch::Unicast,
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
        claim_id: ClaimId::try_from(claim_id).unwrap(),
        reg_id: r.reg_id,
        session_id: r.session_id.clone(),
        node_id: r.node_id,
        max,
        lease_ttl: Duration::from_secs(30),
        continuation: None,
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
        let queue_expires_at =
            Ts::try_from(redis_time_micros(&redis).await + QUEUE_EXPIRY_OUT_OF_REACH).unwrap();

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
            "br::begun",
            "br::current_attempt",
            "br::redeliveries",
            "br::retries",
            "br::state",
            "client_id",
            "deadline",
            "dispatch_grace",
            "encrypt",
            "init",
            "op",
            "pattern",
            "result_retention",
            "sampled",
            "scope",
            "span",
            "state",
            "tenant",
            "timeout",
            "timeout_ms",
            "trace_id",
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
        ("sampled", "0".to_owned()),
        ("trace_id", String::new()),
        ("state", "ADMITTED".to_owned()),
        ("br::state", "ADMITTED".to_owned()),
        ("br::current_attempt", "1".to_owned()),
        ("br::begun", "0".to_owned()),
        ("deadline", (admitted_at + 60_000_000).to_string()),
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
        [(id.clone(), admitted_at + 60_000_000)]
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
    call.timeout = Duration::from_secs(60);
    backend.admit(call.clone()).await.unwrap();
    let until = Ts::try_from(redis_time_micros(redis).await + wait_micros).unwrap();
    backend.wait_one(&call.call_id, until, None).await.unwrap();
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

    let queue_expires_at =
        Ts::try_from(redis_time_micros(&redis).await + QUEUE_EXPIRY_OUT_OF_REACH).unwrap();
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
        ostrel_gateway_proto::ostrel::Dispatch::Broadcast.into();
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
async fn the_counts_of_the_cluster_rest_on_an_index_of_calls_in_flight_and_an_index_of_queues() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let call = sample_call();
    let in_flight = || async {
        let members: Vec<String> = redis
            .admin()
            .await
            .zrange("test:calls:by_op", 0, -1)
            .await
            .unwrap();
        members
    };
    let queues = || async {
        let members: Vec<String> = redis
            .admin()
            .await
            .smembers("test:index:queues")
            .await
            .unwrap();
        members
    };

    backend.admit(call.clone()).await.unwrap();
    backend.admit(call.clone()).await.unwrap();
    assert_eq!(
        in_flight().await,
        [format!("{CREATE}\u{1f}{}", call.call_id)],
        "an admission indexes its call once, however often it is sent"
    );
    assert_eq!(queues().await, Vec::<String>::new());

    let queue_expires_at =
        Ts::try_from(redis_time_micros(&redis).await + QUEUE_EXPIRY_OUT_OF_REACH).unwrap();
    backend
        .dispatch(&call.call_id, to_default(queue_expires_at))
        .await
        .unwrap();
    assert_eq!(queues().await, [format!("{CREATE}\u{1f}default")]);

    backend
        .cancel(
            CallSelector::CallId(call.call_id),
            CancelRequest {
                reason: "caller gave up".to_owned(),
                by: "client-a".to_owned(),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        in_flight().await,
        Vec::<String>::new(),
        "the end of the call takes it out of the index"
    );
    assert_eq!(
        backend.cluster_counts().await.unwrap(),
        ClusterCounts::default(),
        "a queue the call left holds nothing, so the counts find none"
    );
    assert_eq!(
        queues().await,
        Vec::<String>::new(),
        "and the read that found it empty drops it from the index"
    );
}

const RECONCILE_BATCH: usize = 100;

async fn plant_stale_index_members(redis: &TestRedis, how_many: usize) {
    let mut connection = redis.admin().await;
    for number in 0..how_many {
        let _: () = connection
            .zadd(
                "test:calls:by_op",
                format!("{CREATE}\u{1f}ghost-{number:04}"),
                0,
            )
            .await
            .unwrap();
    }
}

async fn in_flight_of_create(backend: &RedisBackend) -> u64 {
    backend
        .cluster_counts()
        .await
        .unwrap()
        .calls_in_flight
        .get(&create())
        .copied()
        .unwrap_or(0)
}

#[tokio::test]
async fn a_call_the_index_holds_though_it_ended_is_dropped_by_the_reads_a_batch_at_a_time() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    plant_stale_index_members(&redis, 2 * RECONCILE_BATCH + 50).await;

    let mut seen = Vec::new();
    for _ in 0..3 {
        seen.push(in_flight_of_create(&backend).await);
    }

    assert_eq!(
        seen,
        [150, 50, 0],
        "each read drops one batch of members no active call stands behind"
    );
}

#[tokio::test]
async fn a_stale_member_among_calls_in_flight_is_dropped_and_the_real_calls_stay() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let call = sample_call();
    backend.admit(call.clone()).await.unwrap();
    plant_stale_index_members(&redis, 1).await;

    assert_eq!(in_flight_of_create(&backend).await, 1);
    assert_eq!(in_flight_of_create(&backend).await, 1);
}

#[tokio::test]
async fn the_check_of_stale_members_resumes_after_the_batch_it_ended_on() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let mut connection = redis.admin().await;
    for number in 0..(RECONCILE_BATCH + 20) {
        let call_id = format!("real-{number:04}");
        let _: () = connection
            .zadd("test:calls:active", &call_id, 1)
            .await
            .unwrap();
        let _: () = connection
            .hset(format!("test:call:{call_id}"), "op", CREATE)
            .await
            .unwrap();
        let _: () = connection
            .zadd("test:calls:by_op", format!("{CREATE}\u{1f}{call_id}"), 0)
            .await
            .unwrap();
    }
    let _: () = connection
        .zadd("test:calls:by_op", format!("{CREATE}\u{1f}zghost"), 0)
        .await
        .unwrap();

    let first = in_flight_of_create(&backend).await;
    let second = in_flight_of_create(&backend).await;

    assert_eq!(
        (first, second),
        (121, 120),
        "the batch of the first read holds only calls in flight; the ghost lies past it"
    );
}

#[tokio::test]
async fn a_member_of_the_index_without_its_separator_is_skipped_by_every_read_and_removed_once_the_check_reaches_it()
 {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let mut connection = redis.admin().await;
    for number in 0..(RECONCILE_BATCH + 20) {
        let call_id = format!("real-{number:04}");
        let _: () = connection
            .zadd("test:calls:active", &call_id, 1)
            .await
            .unwrap();
        let _: () = connection
            .hset(format!("test:call:{call_id}"), "op", CREATE)
            .await
            .unwrap();
        let _: () = connection
            .zadd("test:calls:by_op", format!("{CREATE}\u{1f}{call_id}"), 0)
            .await
            .unwrap();
    }
    let moving = "acme.orders.v1.Orders/Move";
    for (key, member) in [
        ("test:calls:by_op", format!("{moving}\u{1f}moving-0001")),
        ("test:calls:active", "moving-0001".to_owned()),
    ] {
        let score = i32::from(key.ends_with("active"));
        let _: () = connection.zadd(key, member, score).await.unwrap();
    }
    let _: () = connection
        .hset("test:call:moving-0001", "op", moving)
        .await
        .unwrap();
    let foreign = format!("{CREATE}zz-foreign-member");
    let _: () = connection
        .zadd("test:calls:by_op", &foreign, 0)
        .await
        .unwrap();

    let in_flight = || async {
        let counts = backend.cluster_counts().await.unwrap().calls_in_flight;
        (
            counts.get(&create()).copied().unwrap_or(0),
            counts.get(&moving.parse().unwrap()).copied().unwrap_or(0),
        )
    };
    let first = in_flight().await;
    let kept: Option<f64> = connection
        .zscore("test:calls:by_op", &foreign)
        .await
        .unwrap();
    let second = in_flight().await;
    let removed: Option<f64> = connection
        .zscore("test:calls:by_op", &foreign)
        .await
        .unwrap();

    assert_eq!(
        (first, second),
        ((120, 1), (120, 1)),
        "a member that is not of the index's shape is no call and no error of the read"
    );
    assert_eq!(
        kept,
        Some(0.0),
        "the first check ended before the member, so the read only skipped it"
    );
    assert_eq!(removed, None, "the check that reached it removed it");
}

#[tokio::test]
async fn an_active_call_the_index_lacks_is_found_by_the_reads_within_a_bounded_number_of_them() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let planted = 10 * RECONCILE_BATCH;
    let mut connection = redis.admin().await;
    for number in 0..planted {
        let call_id = format!("lost-{number:04}");
        let _: () = connection
            .zadd("test:calls:active", &call_id, 1)
            .await
            .unwrap();
        let _: () = connection
            .hset(format!("test:call:{call_id}"), "op", CREATE)
            .await
            .unwrap();
    }

    let first = in_flight_of_create(&backend).await;
    assert!(
        first < planted as u64,
        "one read finds a batch, not all: {first}"
    );
    let mut reads = 1;
    let mut last = first;
    while last < planted as u64 && reads < 40 {
        last = in_flight_of_create(&backend).await;
        reads += 1;
    }
    assert_eq!(last, planted as u64, "found after {reads} reads");
}

#[tokio::test]
async fn an_active_call_whose_record_is_gone_is_not_indexed() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let _: () = redis
        .admin()
        .await
        .zadd("test:calls:active", "recordless", 1)
        .await
        .unwrap();

    assert_eq!(in_flight_of_create(&backend).await, 0);
    let members: Vec<String> = redis
        .admin()
        .await
        .zrange("test:calls:by_op", 0, -1)
        .await
        .unwrap();
    assert_eq!(members, Vec::<String>::new());
}

#[tokio::test]
async fn dispatch_enqueues_the_invocation_in_its_group_queue_with_its_queue_entry() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let call = sample_call();
    let call_key = format!("test:call:{}", call.call_id);
    backend.admit(call.clone()).await.unwrap();
    let queue_expires_at =
        Ts::try_from(redis_time_micros(&redis).await + QUEUE_EXPIRY_OUT_OF_REACH).unwrap();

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
    let queue_expires_at =
        Ts::try_from(redis_time_micros(&redis).await + QUEUE_EXPIRY_OUT_OF_REACH).unwrap();
    backend
        .dispatch(&call.call_id, to_default(queue_expires_at))
        .await
        .unwrap();

    let claimed = backend
        .claim_invocations(claim_of(&r, "claim-1", 1))
        .await
        .unwrap();

    let [invocation] = claimed.invocations.as_slice() else {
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
        let queue_expires_at =
            Ts::try_from(redis_time_micros(&redis).await + QUEUE_EXPIRY_OUT_OF_REACH).unwrap();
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

        assert_eq!(claimed, Claimed::default(), "{field}");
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
    let clock = Arc::new(ManualClock::new(Ts::try_from(5_000_000).unwrap()));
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

    clock.set(Ts::try_from(65_000_000).unwrap()).unwrap();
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
    let queue_expires_at =
        Ts::try_from(redis_time_micros(&redis).await + QUEUE_EXPIRY_OUT_OF_REACH).unwrap();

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
    let queue_expires_at =
        Ts::try_from(redis_time_micros(redis).await + QUEUE_EXPIRY_OUT_OF_REACH).unwrap();
    backend
        .dispatch(&call.call_id, to_default(queue_expires_at))
        .await
        .unwrap();
    let mut claimed = backend
        .claim_invocations(claim_of(&r, &format!("claim-of-{}", call.call_id), 1))
        .await
        .unwrap();
    claimed.invocations.pop().unwrap().attempt_ref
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
    let declared = ostrel_gateway_proto::ostrel::gateway::v1::AppError {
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
async fn a_progress_report_of_any_text_is_read_back_as_reported_with_a_stamp_whose_instant_is_pinned_on_the_injected_clock()
 {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let call = sample_call();
    let attempt = run_call(&redis, &backend, &call).await;
    let report = ostrel_gateway_proto::ostrel::gateway::v1::Progress {
        percent: Some(0),
        message: "ünïcode \"quoted\"\n\u{0}".to_owned(),
        at: None,
    };

    let states = backend
        .progress(&[AttemptProgress {
            attempt_ref: attempt,
            session_id: SessionId::try_from("s1").unwrap(),
            node_id: NodeId::generate(),
            lease_ttl: Duration::from_secs(30),
            progress: Some(ostrel_backend::types::ReportedProgress {
                id: ostrel_backend::types::ReportId::from_nonzero(std::num::NonZeroU64::MIN),
                progress: report.clone(),
            }),
        }])
        .await
        .unwrap();

    assert_eq!(states, [AttemptState::Running]);
    let stored = backend
        .call(&call.call_id)
        .await
        .unwrap()
        .and_then(|record| record.progress)
        .unwrap();
    assert!(stored.at.is_some(), "the Backend stamps the report");
    assert_eq!(
        ostrel_gateway_proto::ostrel::gateway::v1::Progress { at: None, ..stored },
        report
    );
}

#[cfg(feature = "test-clock")]
mod test_clock {
    use std::time::Duration;

    use ostrel_backend::ManualClock;
    use ostrel_values::Ts;

    use super::*;

    const LIMIT: i64 = 9_007_199_254_740_992;

    /// The timeout that puts the deadline of a call admitted at `now` at the limit.
    fn until_the_limit(now: Ts) -> Duration {
        Duration::from_micros((LIMIT - now.unix_micros()).unsigned_abs())
    }

    pub(super) async fn connect_at(
        redis: &TestRedis,
        now: i64,
    ) -> (RedisBackend, Arc<ManualClock>) {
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

        let reading = connect(&redis).await.now().await.unwrap().unix_micros();

        crate::test_support::assert_is_a_wall_clock_reading(reading);
    }

    /// The count of `members` and of a limited claim treat an attempt whose lease has passed as running no more,
    /// so only the set itself shows that resolving it lost took its place out.
    #[tokio::test]
    async fn resolving_a_lost_lease_takes_the_place_of_an_attempt_of_a_call_without_a_limit_out_of_the_set()
     {
        let redis = TestRedis::start().await;
        let (backend, clock) = connect_at(&redis, 5_000_000).await;
        let r = registration("default");
        backend.register(r.clone()).await.unwrap();
        let call = sample_call();
        backend.admit(call.clone()).await.unwrap();
        let queue_expires_at = Ts::try_from(5_000_000 + QUEUE_EXPIRY_OUT_OF_REACH).unwrap();
        backend
            .dispatch(&call.call_id, to_default(queue_expires_at))
            .await
            .unwrap();
        let mut request = claim_of(&r, "short-lease", 1);
        request.lease_ttl = Duration::from_secs(10);
        let attempt = backend
            .claim_invocations(request)
            .await
            .unwrap()
            .invocations
            .pop()
            .unwrap()
            .attempt_ref;
        let member = format!("{}||1", call.call_id);
        assert_eq!(
            scored(&redis, GINFLIGHT).await,
            [(member, 15_000_000)],
            "the attempt holds a place until its lease ends"
        );

        clock.advance(Duration::from_secs(10)).unwrap();
        backend
            .resolve(Resolve {
                reason: ResolveReason::AttemptLost,
                target: ResolveTarget::Attempt(attempt),
                next: Next::Final,
            })
            .await
            .unwrap();

        assert_eq!(scored(&redis, GINFLIGHT).await, []);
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

        assert_eq!(
            backend
                .members(&create(), &NodeId::generate())
                .await
                .unwrap(),
            Vec::new()
        );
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
            sdk: None,
            ..registration("blue")
        };
        let second = Registration {
            lease_ttl: Duration::from_secs(5),
            sdk: None,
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
            .claim_expired(
                ClaimId::generate(),
                ExpiryKind::NodeLease,
                1,
                Duration::from_secs(2),
            )
            .await
            .unwrap_err();

        assert_eq!(
            invalid_detail(error),
            format!("a ttl of 2s from {now} ends beyond the backend time range")
        );
    }

    fn report(message: &str) -> ostrel_gateway_proto::ostrel::gateway::v1::Progress {
        ostrel_gateway_proto::ostrel::gateway::v1::Progress {
            percent: Some(10),
            message: message.to_owned(),
            at: None,
        }
    }

    async fn report_as_this_node(
        backend: &RedisBackend,
        attempt: &AttemptRef,
        report: &ostrel_gateway_proto::ostrel::gateway::v1::Progress,
        id: u64,
    ) {
        let states = backend
            .progress(&[AttemptProgress {
                attempt_ref: attempt.clone(),
                session_id: SessionId::try_from("s1").unwrap(),
                node_id: NodeId::generate(),
                lease_ttl: Duration::from_secs(30),
                progress: Some(ostrel_backend::types::ReportedProgress {
                    id: ostrel_backend::types::ReportId::from_nonzero(
                        std::num::NonZeroU64::new(id).unwrap(),
                    ),
                    progress: report.clone(),
                }),
            }])
            .await
            .unwrap();
        assert_eq!(states, [AttemptState::Running]);
    }

    async fn read_progress(
        backend: &RedisBackend,
        call: &NewCall,
    ) -> ostrel_gateway_proto::ostrel::gateway::v1::Progress {
        backend
            .call(&call.call_id)
            .await
            .unwrap()
            .unwrap()
            .progress
            .unwrap()
    }

    fn at(micros: i64) -> ostrel_values::Ts {
        Ts::try_from(micros).unwrap()
    }

    #[tokio::test]
    async fn a_report_is_stored_with_the_backend_time_of_its_recording_as_plain_microseconds() {
        let redis = TestRedis::start().await;
        let (backend, clock) = connect_at(&redis, 1_000_000).await;
        let call = sample_call();
        let attempt = run_call(&redis, &backend, &call).await;
        let (first, second) = (report("first"), report("second"));

        report_as_this_node(&backend, &attempt, &first, 1).await;
        let key = format!("test:call:{}", call.call_id);
        let stored: Option<String> = redis.admin().await.hget(&key, "progress_at").await.unwrap();
        assert_eq!(stored.as_deref(), Some("1000000"));
        assert_eq!(
            read_progress(&backend, &call).await,
            ostrel_gateway_proto::ostrel::gateway::v1::Progress {
                at: Some(at(1_000_000).into()),
                ..first
            }
        );

        clock.advance(Duration::from_secs(5)).unwrap();
        report_as_this_node(&backend, &attempt, &second, 2).await;
        assert_eq!(
            read_progress(&backend, &call).await,
            ostrel_gateway_proto::ostrel::gateway::v1::Progress {
                at: Some(at(6_000_000).into()),
                ..second
            }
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
        call.timeout = until_the_limit(backend.now().await.unwrap());
        let policy = call.record.policy.as_mut().unwrap();
        policy.attempt_timeout_ms = Some(60_000);
        policy.progress_interval_ms = Some(10_000);
        backend.admit(call.clone()).await.unwrap();
        backend
            .dispatch(&call.call_id, to_default(Ts::try_from(LIMIT).unwrap()))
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
            sdk: None,
            ..registration("default")
        };
        backend.register(r.clone()).await.unwrap();
        let mut call = sample_call();
        call.timeout = until_the_limit(backend.now().await.unwrap());
        backend.admit(call.clone()).await.unwrap();
        backend
            .dispatch(&call.call_id, to_default(Ts::try_from(LIMIT).unwrap()))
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
        call.timeout = until_the_limit(backend.now().await.unwrap());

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
        call.timeout = until_the_limit(backend.now().await.unwrap());
        backend.admit(call.clone()).await.unwrap();
        backend
            .dispatch(&call.call_id, to_default(Ts::try_from(LIMIT).unwrap()))
            .await
            .unwrap();
        let mut claimed = backend
            .claim_invocations(claim_of(&r, "claim-1", 1))
            .await
            .unwrap();
        claimed.invocations.pop().unwrap().attempt_ref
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
        call.timeout = until_the_limit(backend.now().await.unwrap());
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
    async fn sweeping_dedup_deletes_a_record_at_the_end_of_its_window_and_not_a_microsecond_before()
    {
        const START: i64 = 1_000;
        const WINDOW_MICROS: i64 = 3_600_000_000;
        let redis = TestRedis::start().await;
        let (backend, clock) = connect_at(&redis, START).await;
        let call = idempotent_sample();
        let attempt = run_call(&redis, &backend, &call).await;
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
        let ends = START + WINDOW_MICROS;

        clock.set(Ts::try_from(ends - 1).unwrap()).unwrap();
        let before = backend.sweep(SweepKind::Dedup, 10).await.unwrap();
        clock.set(Ts::try_from(ends).unwrap()).unwrap();
        let at = backend.sweep(SweepKind::Dedup, 10).await.unwrap();
        let again = backend.sweep(SweepKind::Dedup, 10).await.unwrap();

        assert_eq!((before, at, again), (0, 1, 0));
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
    async fn the_registrations_of_one_op_are_read_from_that_ops_members_and_not_by_walking_every_registration()
     {
        let redis = TestRedis::start().await;
        let (backend, _clock) = connect_at(&redis, 1_000).await;
        let serving = registration("blue");
        backend.register(serving.clone()).await.unwrap();
        redis
            .admin()
            .await
            .zrem::<_, _, ()>("test:regs", serving.reg_id.to_string())
            .await
            .unwrap();
        let of_the_op = RegFilter {
            op: Some(create()),
            ..RegFilter::default()
        };
        let one = Page {
            after: None,
            limit: NonZeroU32::MIN,
        };

        let listed = backend.registrations(of_the_op, one.clone()).await.unwrap();

        assert_eq!(
            listed
                .items
                .iter()
                .map(|info| info.registration.reg_id)
                .collect::<Vec<_>>(),
            vec![serving.reg_id],
            "found by the op's members although the set of every registration no longer holds it"
        );
        let of_every_op = backend
            .registrations(RegFilter::default(), one)
            .await
            .unwrap();
        assert_eq!(
            of_every_op.items.len(),
            0,
            "while a listing of every registration reads that set, which is how the arrangement is told apart"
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
        call.timeout = Duration::from_secs(2_000_000_000);
        backend.admit(call.clone()).await.unwrap();
        let until = Ts::try_from(clock.now().unix_micros() + 5_000_000).unwrap();
        backend.wait_one(&call.call_id, until, None).await.unwrap();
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
            .claim_expired(
                ClaimId::generate(),
                ExpiryKind::Wait,
                10,
                Duration::from_secs(30),
            )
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
    assert!(
        matches!(
            admission,
            Admission::Admitted { call_id, made: Made::New, .. } if call_id == successor.call_id
        ),
        "{admission:?}"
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
    let queue_expires_at =
        Ts::try_from(redis_time_micros(&redis).await + QUEUE_EXPIRY_OUT_OF_REACH).unwrap();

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
        .claim_invocations(ClaimRequest {
            continuation: first.continuation.clone(),
            ..claim_of(&r, "claim-2", 1)
        })
        .await
        .unwrap();

    assert_eq!(
        (
            first.invocations.len(),
            first.continuation.is_some(),
            left_after_first
        ),
        (0, true, 45),
        "256 stale entries are deleted and the claim stops; 44 and the real invocation are left"
    );
    assert_eq!(
        (second.invocations.len(), second.continuation.is_some()),
        (1, false),
        "the claim that carries the continuation deletes the 44 left and takes the invocation"
    );
    assert_eq!(scored(&redis, QUEUE).await.len(), 0);
}

/// A queue expiry no machine reaches while a test runs: two hours, where the slowest failure bound is minutes.
const QUEUE_EXPIRY_OUT_OF_REACH: i64 = 7_200_000_000;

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
    let queue_expires_at =
        Ts::try_from(redis_time_micros(redis).await + QUEUE_EXPIRY_OUT_OF_REACH).unwrap();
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
        claimed.invocations.len(),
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
        claimed.invocations.len(),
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

    let members = backend
        .members(&create(), &NodeId::generate())
        .await
        .unwrap();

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
    let queue_expires_at =
        Ts::try_from(redis_time_micros(&redis).await + QUEUE_EXPIRY_OUT_OF_REACH).unwrap();
    backend
        .dispatch(&call.call_id, to_default(queue_expires_at))
        .await
        .unwrap();
    let claimed = backend
        .claim_invocations(claim_of(&r, "claim-1", 1))
        .await
        .unwrap();
    let [invocation] = claimed.invocations.as_slice() else {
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
    use ostrel_values::Ts;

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
async fn a_claim_gives_the_attempt_the_span_id_of_its_dispatch_and_the_call_keeps_its_own() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let call = sample_call();
    let r = registration("default");
    backend.register(r.clone()).await.unwrap();
    backend.admit(call.clone()).await.unwrap();
    let queue_expires_at =
        Ts::try_from(redis_time_micros(&redis).await + QUEUE_EXPIRY_OUT_OF_REACH).unwrap();
    backend
        .dispatch(&call.call_id, to_default(queue_expires_at))
        .await
        .unwrap();
    let claim = claim_of(&r, "claim-of-the-call", 1);
    let claimed = backend.claim_invocations(claim).await.unwrap();
    let dispatched = ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN);
    assert_eq!(claimed.invocations[0].attempt_span_id, dispatched);
    let stored = backend.call(&call.call_id).await.unwrap().unwrap();
    assert_eq!(stored.span_id, call.span_id);
    assert_eq!(stored.branches[0].attempts[0].span_id, dispatched);
}

/// An entry of a Redis Stream as XRANGE replies: its id and its field and value pairs.
type StreamEntry = (String, Vec<(String, Vec<u8>)>);

fn streaming_call() -> NewCall {
    let mut call = sample_call();
    call.record.exchange_pattern = ExchangePattern::Channel.into();
    call.record.policy.as_mut().unwrap().stream = Some(
        ostrel_proto::ostrel::internal::v1::policy_snapshot::Stream {
            window_items: 8,
            window_bytes: 4096,
            max_item_bytes: 1024,
            max_items: None,
            idle_timeout_ms: 30_000,
            validate_items: true,
        },
    );
    call
}

fn up(call: &NewCall) -> StreamRef {
    StreamRef {
        call_id: call.call_id,
        direction: StreamDirection::Up,
    }
}

fn item(seq: u64, text: &'static str) -> StreamItem {
    StreamItem::Item {
        seq,
        payload: Bytes::from_static(text.as_bytes()),
        charged: u64::try_from(text.len()).expect("a test payload fits"),
    }
}

#[tokio::test]
async fn an_item_is_stored_under_the_id_0_and_its_seq_and_the_grant_and_counts_in_the_call_hash() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let call = streaming_call();
    backend.admit(call.clone()).await.unwrap();
    backend.grant(&up(&call), 3, 100).await.unwrap();

    backend.append(&up(&call), item(1, "one")).await.unwrap();
    backend.append(&up(&call), item(2, "two")).await.unwrap();
    backend
        .append(&up(&call), StreamItem::End { seq: 3 })
        .await
        .unwrap();

    let mut admin = redis.admin().await;
    let stream = format!("{PREFIX}call:{}:s:up", call.call_id);
    let entries: Vec<StreamEntry> = redis::cmd("XRANGE")
        .arg(&stream)
        .arg("-")
        .arg("+")
        .query_async(&mut admin)
        .await
        .unwrap();
    assert_eq!(
        entries,
        vec![
            (
                "0-1".to_owned(),
                vec![
                    ("p".to_owned(), b"one".to_vec()),
                    ("c".to_owned(), b"3".to_vec())
                ]
            ),
            (
                "0-2".to_owned(),
                vec![
                    ("p".to_owned(), b"two".to_vec()),
                    ("c".to_owned(), b"3".to_vec())
                ]
            ),
            ("0-3".to_owned(), vec![("e".to_owned(), b"1".to_vec())]),
        ]
    );
    let fields: Vec<Option<String>> = redis::cmd("HMGET")
        .arg(format!("{PREFIX}call:{}", call.call_id))
        .arg("s:up:gseq")
        .arg("s:up:gbytes")
        .arg("s:up:last")
        .arg("s:up:bytes")
        .arg("s:up:closed")
        .arg("stream_idle")
        .query_async(&mut admin)
        .await
        .unwrap();
    assert_eq!(
        fields,
        ["3", "100", "3", "6", "1", "30000000"].map(|field| Some(field.to_owned()))
    );
}

#[tokio::test]
async fn an_entry_written_before_items_were_charged_is_read_as_charged_its_payload_length() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let call = streaming_call();
    backend.admit(call.clone()).await.unwrap();
    backend.grant(&up(&call), 2, 100).await.unwrap();
    let mut admin = redis.admin().await;
    let stream = format!("{PREFIX}call:{}:s:up", call.call_id);
    for (id, payload) in [("0-1", "one"), ("0-2", "three")] {
        let added: String = redis::cmd("XADD")
            .arg(&stream)
            .arg(id)
            .arg("p")
            .arg(payload)
            .query_async(&mut admin)
            .await
            .unwrap();
        assert_eq!(added, id);
    }

    assert_eq!(
        backend.read(&up(&call), 1, 10).await.unwrap(),
        vec![item(1, "one"), item(2, "three")]
    );
}

#[tokio::test]
async fn a_read_trims_the_entries_before_its_seq_and_the_last_entry_stays_a_duplicate() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let call = streaming_call();
    backend.admit(call.clone()).await.unwrap();
    backend.grant(&up(&call), 4, 100).await.unwrap();
    for (seq, text) in [(1, "a"), (2, "b"), (3, "c"), (4, "d")] {
        backend.append(&up(&call), item(seq, text)).await.unwrap();
    }
    let stream = format!("{PREFIX}call:{}:s:up", call.call_id);
    let mut admin = redis.admin().await;

    assert_eq!(
        backend.read(&up(&call), 3, 10).await.unwrap(),
        vec![item(3, "c"), item(4, "d")]
    );
    let left: Vec<String> = redis::cmd("XRANGE")
        .arg(&stream)
        .arg("-")
        .arg("+")
        .query_async::<Vec<StreamEntry>>(&mut admin)
        .await
        .unwrap()
        .into_iter()
        .map(|(id, _fields)| id)
        .collect();
    assert_eq!(left, ["0-3", "0-4"], "a read trims what it passed");
    assert_eq!(backend.read(&up(&call), 5, 10).await.unwrap(), Vec::new());
    let length: u64 = redis::cmd("XLEN")
        .arg(&stream)
        .query_async(&mut admin)
        .await
        .unwrap();
    assert_eq!(length, 0, "a read past the last entry trims every entry");
    assert_eq!(
        backend.append(&up(&call), item(4, "d")).await.unwrap(),
        AppendResult::Duplicate,
        "the last entry is a duplicate though it was trimmed"
    );
    assert_eq!(
        backend.append(&up(&call), item(4, "other")).await.unwrap(),
        AppendResult::SeqConflict
    );
}

#[tokio::test]
async fn a_revision_sweep_leaves_the_latest_revision_where_one_revision_is_retained_whatever_the_age()
 {
    let redis = TestRedis::start().await;
    let clock = Arc::new(ManualClock::new(Ts::try_from(1_000_000).unwrap()));
    let backend = RedisBackend::connect_with_clock(
        redis.settings(PREFIX).with_retention(Retention {
            revisions: NonZeroU32::MIN,
            revision_age: Duration::ZERO,
            ..Retention::default()
        }),
        Arc::clone(&clock),
    )
    .await
    .unwrap();
    let orders: ContractPackage = "acme.orders.v1".parse().unwrap();
    for (expect, digit) in [(0_u64, "1"), (1, "2"), (2, "3")] {
        let write = RevisionWrite {
            package: orders.clone(),
            content_hash: format!("sha256:{digit:0>64}").parse().unwrap(),
            descriptor_set: Bytes::from_static(b"x"),
            pushed_by: "admin".to_owned(),
            forced: false,
            change_summary: String::new(),
        };
        backend
            .put_revision(write, Seq::from(expect))
            .await
            .unwrap();
        clock.advance(Duration::from_micros(10)).unwrap();
    }

    assert_eq!(backend.sweep(SweepKind::Revisions, 10).await.unwrap(), 2);
    let kept: Vec<u32> = backend
        .revisions(&orders)
        .await
        .unwrap()
        .iter()
        .map(|meta| meta.revision.get())
        .collect();
    assert_eq!(kept, vec![3]);
}

/// How many times the server ran each command since its statistics were reset, less what the test and the
/// connections' own upkeep run (`INFO`, `CONFIG`, `PING`, `CLIENT`, `HELLO`).
async fn commands_run(redis: &TestRedis) -> BTreeMap<String, u64> {
    let stats: String = redis::cmd("INFO")
        .arg("commandstats")
        .query_async(&mut redis.admin().await)
        .await
        .unwrap();
    stats
        .lines()
        .filter_map(|line| line.strip_prefix("cmdstat_"))
        .filter_map(|line| {
            let (name, rest) = line.split_once(':')?;
            let calls = rest.strip_prefix("calls=")?.split(',').next()?;
            Some((name.to_owned(), calls.parse().unwrap()))
        })
        .filter(|(name, _)| !["info", "config", "ping", "client", "hello"].contains(&name.as_str()))
        .collect()
}

async fn reset_commands_run(redis: &TestRedis) {
    redis::cmd("CONFIG")
        .arg("RESETSTAT")
        .query_async::<()>(&mut redis.admin().await)
        .await
        .unwrap();
}

/// The commands the server runs for `step`, which starts from reset statistics.
async fn commands_of<F: Future<Output = ()>>(redis: &TestRedis, step: F) -> BTreeMap<String, u64> {
    reset_commands_run(redis).await;
    step.await;
    commands_run(redis).await
}

fn local_claim_of(r: &Registration, claim_id: &str) -> LocalClaim {
    LocalClaim {
        claim_id: ClaimId::try_from(claim_id).unwrap(),
        reg_id: r.reg_id,
        session_id: r.session_id.clone(),
        node_id: r.node_id,
        lease_ttl: Duration::from_secs(30),
    }
}

/// A registration of the default group that can claim as many as the tests run.
fn roomy_registration() -> Registration {
    Registration {
        capacity: 200,
        ..registration("default")
    }
}

/// Queues `count` calls without a group limit for the default group and has `r` claim them all.
async fn run_unlimited(
    redis: &TestRedis,
    backend: &RedisBackend,
    r: &Registration,
    count: u32,
    claim_id: &str,
) -> Vec<AttemptRef> {
    for _ in 0..count {
        queue_for_default(redis, backend, &sample_call()).await;
    }
    let claimed = backend
        .claim_invocations(claim_of(r, claim_id, count))
        .await
        .unwrap();
    assert_eq!(claimed.invocations.len(), usize::try_from(count).unwrap());
    claimed
        .invocations
        .into_iter()
        .map(|invocation| invocation.attempt_ref)
        .collect()
}

const RUNNING_ATTEMPTS: u32 = 60;

/// The server runs the same commands for a claim of a call without a group limit whether no attempt of its op runs
/// in the group or sixty do: the claim reads no member of the group's set, since no limit asks for the count. The
/// first attempt is claimed and ended before anything is counted, so that loading the scripts is not counted.
#[tokio::test]
async fn a_claim_of_a_call_without_a_group_limit_runs_the_same_commands_whatever_runs_in_the_group()
{
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let r = roomy_registration();
    backend.register(r.clone()).await.unwrap();
    let warm_up = run_unlimited(&redis, &backend, &r, 1, "warm-up").await;
    backend
        .complete(
            &warm_up[0],
            AttemptResult::Ok {
                result: Bytes::from_static(b"done"),
            },
            Next::Final,
        )
        .await
        .unwrap();

    queue_for_default(&redis, &backend, &sample_call()).await;
    let with_none = commands_of(&redis, async {
        let claimed = backend
            .claim_invocations(claim_of(&r, "claim-with-none", 1))
            .await
            .unwrap();
        assert_eq!(claimed.invocations.len(), 1);
    })
    .await;

    run_unlimited(&redis, &backend, &r, RUNNING_ATTEMPTS, "claim-of-many").await;
    queue_for_default(&redis, &backend, &sample_call()).await;
    let with_many = commands_of(&redis, async {
        let claimed = backend
            .claim_invocations(claim_of(&r, "claim-with-many", 1))
            .await
            .unwrap();
        assert_eq!(claimed.invocations.len(), 1);
    })
    .await;

    assert_eq!(
        with_many, with_none,
        "a claim runs the same commands with sixty attempts of the op running in the group as with none"
    );
}

/// As for a claim: the step that dispatches and claims reads no member of the group's set for a call without a
/// group limit.
#[tokio::test]
async fn a_dispatch_and_claim_of_a_call_without_a_group_limit_runs_the_same_commands_whatever_runs_in_the_group()
 {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let r = roomy_registration();
    backend.register(r.clone()).await.unwrap();
    let warm_up = sample_call();
    backend.admit(warm_up.clone()).await.unwrap();
    let queue_expires_at =
        Ts::try_from(redis_time_micros(&redis).await + QUEUE_EXPIRY_OUT_OF_REACH).unwrap();
    let claimed = backend
        .dispatch_and_claim(
            &warm_up.call_id,
            to_default(queue_expires_at),
            local_claim_of(&r, "warm-up"),
        )
        .await
        .unwrap();
    let DispatchedClaim::Claimed { invocation, .. } = claimed else {
        panic!("the warm-up step claims its call: {claimed:?}");
    };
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

    let measure = async |claim_id: &str| {
        let call = sample_call();
        backend.admit(call.clone()).await.unwrap();
        let queue_expires_at =
            Ts::try_from(redis_time_micros(&redis).await + QUEUE_EXPIRY_OUT_OF_REACH).unwrap();
        commands_of(&redis, async {
            let step = backend
                .dispatch_and_claim(
                    &call.call_id,
                    to_default(queue_expires_at),
                    local_claim_of(&r, claim_id),
                )
                .await
                .unwrap();
            assert!(matches!(step, DispatchedClaim::Claimed { .. }), "{step:?}");
        })
        .await
    };
    let with_none = measure("step-with-none").await;
    run_unlimited(&redis, &backend, &r, RUNNING_ATTEMPTS, "claim-of-many").await;
    let with_many = measure("step-with-many").await;

    assert_eq!(
        with_many, with_none,
        "the step runs the same commands with sixty attempts of the op running in the group as with none"
    );
}

/// A claim of a call without a group limit keeps the set bounded by live leases with one range removal by score,
/// and reads no member's call: a member whose lease holds stays, whatever its call, as the count that would drop
/// it is not asked for.
#[tokio::test]
async fn a_claim_without_a_group_limit_drops_the_lapsed_members_by_score_and_reads_no_member() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let r = registration("default");
    backend.register(r.clone()).await.unwrap();
    let now = redis_time_micros(&redis).await;
    let (lapsed, leased_of_a_gone_call) = (
        "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f||1",
        "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e70||1",
    );
    let mut admin = redis.admin().await;
    let _: () = admin.zadd(GINFLIGHT, lapsed, now - 1).await.unwrap();
    let _: () = admin
        .zadd(GINFLIGHT, leased_of_a_gone_call, now + 3_600_000_000)
        .await
        .unwrap();
    let call = sample_call();
    queue_for_default(&redis, &backend, &call).await;

    let claimed = backend
        .claim_invocations(claim_of(&r, "claim-without-a-limit", 1))
        .await
        .unwrap();

    assert_eq!(claimed.invocations.len(), 1);
    let members: BTreeSet<String> = scored(&redis, GINFLIGHT)
        .await
        .into_iter()
        .map(|(member, _)| member)
        .collect();
    assert_eq!(
        members,
        BTreeSet::from([
            format!("{}||1", call.call_id),
            leased_of_a_gone_call.to_owned()
        ]),
        "the lapsed member left, the member whose lease holds stayed though its call is gone, and the new attempt entered"
    );
}

mod members_read {
    use std::time::Duration;

    use ostrel_backend::types::RegRenewal;

    use super::test_clock::connect_at;
    use super::*;

    const INFO: &str = "test:member_info:acme.orders.v1.Orders/Create";
    const MEMBERS: &str = "test:members:acme.orders.v1.Orders/Create";
    const START: i64 = 1_000;
    const FIRST_LEASE_END: i64 = START + 30_000_000;

    async fn connect_at_start(redis: &TestRedis) -> (RedisBackend, Arc<ManualClock>) {
        connect_at(redis, START).await
    }

    fn info_of(credits: u32, node: NodeId, lease_end: i64) -> String {
        format!("{credits}\u{1f}{node}\u{1f}{lease_end}")
    }

    async fn info_entries(redis: &TestRedis) -> BTreeMap<String, String> {
        text_hash(redis, INFO).await
    }

    async fn drop_registration_hash(redis: &TestRedis, r: &Registration) {
        redis
            .admin()
            .await
            .del::<_, ()>(format!("test:reg:{}", r.reg_id))
            .await
            .unwrap();
    }

    /// What an earlier build's renewal does: it moves the registration and the member, and knows no entry.
    async fn renew_as_an_earlier_build_did(
        redis: &TestRedis,
        r: &Registration,
        credits: u32,
        lease_end: i64,
    ) {
        let mut admin = redis.admin().await;
        admin
            .hset_multiple::<_, _, _, ()>(
                format!("test:reg:{}", r.reg_id),
                &[
                    ("advertised_credits", credits.to_string()),
                    ("expires_at", lease_end.to_string()),
                ],
            )
            .await
            .unwrap();
        admin
            .zadd::<_, _, _, ()>(MEMBERS, members_entry("blue", r.reg_id), lease_end)
            .await
            .unwrap();
    }

    fn summary(groups: &[GroupInfo]) -> Vec<(u32, u64, u64)> {
        groups
            .iter()
            .map(|info| {
                (
                    info.live_registrations,
                    info.advertised_credits,
                    info.local_credits,
                )
            })
            .collect()
    }

    /// The read of the members of an op runs the same commands whether one registration serves it or sixty do:
    /// what it reads of each registration is stored beside the op's members, not fetched from each registration.
    #[tokio::test]
    async fn the_members_read_runs_the_same_commands_whatever_number_of_registrations_serve_the_op()
    {
        let redis = TestRedis::start().await;
        let (backend, _clock) = connect_at_start(&redis).await;
        let asker = NodeId::generate();
        backend.register(registration("blue")).await.unwrap();
        backend.members(&create(), &asker).await.unwrap();
        let with_one = commands_of(&redis, async {
            let groups = backend.members(&create(), &asker).await.unwrap();
            assert_eq!(groups[0].live_registrations, 1);
        })
        .await;

        for _ in 1..60 {
            backend.register(registration("blue")).await.unwrap();
        }
        let with_sixty = commands_of(&redis, async {
            let groups = backend.members(&create(), &asker).await.unwrap();
            assert_eq!(groups[0].live_registrations, 60);
        })
        .await;

        assert_eq!(
            with_sixty, with_one,
            "the read runs the same commands with sixty registrations on the op as with one"
        );
    }

    #[tokio::test]
    async fn register_stores_the_credits_node_and_lease_end_of_each_members_entry_of_every_op() {
        let redis = TestRedis::start().await;
        let (backend, _clock) = connect_at_start(&redis).await;
        let other_op: OpId = "acme.orders.v1.Orders/Cancel".parse().unwrap();
        let r = Registration {
            ops: vec![create(), other_op],
            ..registration("blue")
        };

        backend.register(r.clone()).await.unwrap();

        let expected =
            BTreeMap::from([(r.reg_id.to_string(), info_of(4, r.node_id, FIRST_LEASE_END))]);
        assert_eq!(info_entries(&redis).await, expected);
        assert_eq!(
            text_hash(&redis, "test:member_info:acme.orders.v1.Orders/Cancel").await,
            expected
        );
    }

    #[tokio::test]
    async fn registering_again_on_another_node_moves_the_local_slice_with_it() {
        let redis = TestRedis::start().await;
        let (backend, _clock) = connect_at_start(&redis).await;
        let r = registration("blue");
        backend.register(r.clone()).await.unwrap();
        let moved = Registration {
            node_id: NodeId::generate(),
            ..r.clone()
        };

        backend.register(moved.clone()).await.unwrap();

        assert_eq!(
            info_entries(&redis).await,
            BTreeMap::from([(
                r.reg_id.to_string(),
                info_of(4, moved.node_id, FIRST_LEASE_END)
            )])
        );
        let groups = backend.members(&create(), &moved.node_id).await.unwrap();
        assert_eq!(
            (groups[0].local_registrations, groups[0].local_credits),
            (1, 4)
        );
        let groups = backend.members(&create(), &r.node_id).await.unwrap();
        assert_eq!(
            (groups[0].local_registrations, groups[0].local_credits),
            (0, 0)
        );
    }

    #[tokio::test]
    async fn a_renewal_stores_the_credits_and_lease_end_it_makes_and_the_members_read_reports_them()
    {
        let redis = TestRedis::start().await;
        let (backend, clock) = connect_at_start(&redis).await;
        let r = registration("blue");
        backend.register(r.clone()).await.unwrap();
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
            info_entries(&redis).await,
            BTreeMap::from([(
                r.reg_id.to_string(),
                info_of(2, r.node_id, FIRST_LEASE_END + 10_000_000)
            )])
        );
        let groups = backend.members(&create(), &r.node_id).await.unwrap();
        assert_eq!(
            (groups[0].advertised_credits, groups[0].local_credits),
            (2, 2)
        );
    }

    #[tokio::test]
    async fn deregister_removes_its_own_entry_and_leaves_the_others() {
        let redis = TestRedis::start().await;
        let (backend, _clock) = connect_at_start(&redis).await;
        let leaving = registration("blue");
        let staying = registration("blue");
        backend.register(leaving.clone()).await.unwrap();
        backend.register(staying.clone()).await.unwrap();

        backend.deregister(&leaving.reg_id).await.unwrap();

        assert_eq!(
            info_entries(&redis).await,
            BTreeMap::from([(
                staying.reg_id.to_string(),
                info_of(4, staying.node_id, FIRST_LEASE_END)
            )])
        );
    }

    #[tokio::test]
    async fn a_member_without_a_stored_entry_is_read_from_its_registration_and_its_entry_is_restored()
     {
        let redis = TestRedis::start().await;
        let (backend, _clock) = connect_at_start(&redis).await;
        let r = registration("blue");
        backend.register(r.clone()).await.unwrap();
        redis.admin().await.del::<_, ()>(INFO).await.unwrap();

        let groups = backend.members(&create(), &r.node_id).await.unwrap();

        assert_eq!(summary(&groups), [(1, 4, 4)]);
        assert_eq!(
            info_entries(&redis).await,
            BTreeMap::from([(r.reg_id.to_string(), info_of(4, r.node_id, FIRST_LEASE_END))])
        );
    }

    #[tokio::test]
    async fn a_member_without_an_entry_whose_registration_is_gone_is_not_counted() {
        let redis = TestRedis::start().await;
        let (backend, _clock) = connect_at_start(&redis).await;
        let r = registration("blue");
        backend.register(r.clone()).await.unwrap();
        redis.admin().await.del::<_, ()>(INFO).await.unwrap();
        drop_registration_hash(&redis, &r).await;

        assert_eq!(
            backend.members(&create(), &r.node_id).await.unwrap(),
            Vec::new()
        );
    }

    /// The declared change of the read: what it reports of a member comes from the entry, so a registration
    /// whose hash is gone while its lease holds still counts, as an attempt whose call is gone counts in the
    /// running count.
    #[tokio::test]
    async fn a_member_with_an_entry_counts_while_its_lease_holds_though_its_registration_is_gone() {
        let redis = TestRedis::start().await;
        let (backend, _clock) = connect_at_start(&redis).await;
        let r = registration("blue");
        backend.register(r.clone()).await.unwrap();
        drop_registration_hash(&redis, &r).await;

        let groups = backend.members(&create(), &r.node_id).await.unwrap();

        assert_eq!(summary(&groups), [(1, 4, 4)]);
    }

    #[tokio::test]
    async fn a_lapsed_member_is_not_read_and_its_entry_stays_until_its_registration_is_swept() {
        let redis = TestRedis::start().await;
        let (backend, clock) = connect_at_start(&redis).await;
        let r = registration("blue");
        backend.register(r.clone()).await.unwrap();
        clock.advance(Duration::from_secs(30)).unwrap();

        assert_eq!(
            backend.members(&create(), &r.node_id).await.unwrap(),
            Vec::new()
        );
        assert_eq!(
            info_entries(&redis).await,
            BTreeMap::from([(r.reg_id.to_string(), info_of(4, r.node_id, FIRST_LEASE_END))]),
            "the read drops the member and leaves its entry to the sweep of the registration"
        );

        assert_eq!(
            backend.sweep(SweepKind::Registrations, 10).await.unwrap(),
            1
        );
        assert_eq!(info_entries(&redis).await, BTreeMap::new());
    }

    #[tokio::test]
    async fn the_entry_of_a_lapsed_lease_goes_with_its_registration_when_it_is_swept() {
        let redis = TestRedis::start().await;
        let (backend, clock) = connect_at_start(&redis).await;
        let lapsing = registration("blue");
        backend.register(lapsing.clone()).await.unwrap();
        clock.advance(Duration::from_secs(20)).unwrap();
        let staying = registration("blue");
        backend.register(staying.clone()).await.unwrap();
        clock.advance(Duration::from_secs(10)).unwrap();

        assert_eq!(
            backend.sweep(SweepKind::Registrations, 10).await.unwrap(),
            1
        );

        assert_eq!(
            info_entries(&redis).await,
            BTreeMap::from([(
                staying.reg_id.to_string(),
                info_of(4, staying.node_id, FIRST_LEASE_END + 20_000_000)
            )])
        );
    }

    /// Native expiry cannot be reached under the injected clock, so the state it leaves, a registration hash
    /// that is gone while its listing entries stay, is made by deleting the hash.
    #[tokio::test]
    async fn deregistering_a_registration_its_native_expiry_deleted_removes_its_entry_and_member() {
        let redis = TestRedis::start().await;
        let (backend, _clock) = connect_at_start(&redis).await;
        let r = registration("blue");
        backend.register(r.clone()).await.unwrap();
        drop_registration_hash(&redis, &r).await;

        assert_eq!(
            backend.deregister(&r.reg_id).await.unwrap(),
            Deregistration::Absent
        );

        assert_eq!(stored_keys(&redis).await, Vec::<String>::new());
    }

    /// As above, the hash deleted stands for the native expiry.
    #[tokio::test]
    async fn registering_again_with_other_ops_after_the_native_expiry_leaves_no_entry_of_the_old_ops()
     {
        let redis = TestRedis::start().await;
        let (backend, _clock) = connect_at_start(&redis).await;
        let other_op: OpId = "acme.orders.v1.Orders/Cancel".parse().unwrap();
        let r = registration("blue");
        backend.register(r.clone()).await.unwrap();
        drop_registration_hash(&redis, &r).await;
        let again = Registration {
            ops: vec![other_op],
            ..r.clone()
        };

        backend.register(again).await.unwrap();

        assert_eq!(info_entries(&redis).await, BTreeMap::new());
        assert_eq!(scored(&redis, MEMBERS).await, []);
        assert_eq!(
            text_hash(&redis, "test:member_info:acme.orders.v1.Orders/Cancel").await,
            BTreeMap::from([(r.reg_id.to_string(), info_of(4, r.node_id, FIRST_LEASE_END))])
        );
    }

    /// An earlier build renews the registration and the member but never the entry: the entry still names the
    /// lease it was written for, so the read does not trust it and reports the registration, then rewrites it.
    #[tokio::test]
    async fn an_entry_written_for_an_earlier_lease_is_not_trusted_and_is_rewritten_from_the_registration()
     {
        let redis = TestRedis::start().await;
        let (backend, _clock) = connect_at_start(&redis).await;
        let r = registration("blue");
        backend.register(r.clone()).await.unwrap();
        let renewed_end = FIRST_LEASE_END + 5_000_000;
        renew_as_an_earlier_build_did(&redis, &r, 0, renewed_end).await;

        let groups = backend.members(&create(), &r.node_id).await.unwrap();

        assert_eq!(summary(&groups), [(1, 0, 0)]);
        assert_eq!(
            info_entries(&redis).await,
            BTreeMap::from([(r.reg_id.to_string(), info_of(0, r.node_id, renewed_end))])
        );
    }

    #[tokio::test]
    async fn an_entry_of_the_current_lease_is_reported_as_stored_until_a_renewal_rewrites_it() {
        let redis = TestRedis::start().await;
        let (backend, _clock) = connect_at_start(&redis).await;
        let r = registration("blue");
        backend.register(r.clone()).await.unwrap();
        redis
            .admin()
            .await
            .hset::<_, _, _, ()>(
                INFO,
                r.reg_id.to_string(),
                info_of(9, r.node_id, FIRST_LEASE_END),
            )
            .await
            .unwrap();

        let before = backend.members(&create(), &r.node_id).await.unwrap();
        backend
            .renew(
                &r.session_id,
                &[RegRenewal {
                    reg_id: r.reg_id,
                    advertised_credits: 1,
                }],
            )
            .await
            .unwrap();
        let after = backend.members(&create(), &r.node_id).await.unwrap();

        assert_eq!(summary(&before), [(1, 9, 9)]);
        assert_eq!(summary(&after), [(1, 1, 1)]);
    }

    #[tokio::test]
    async fn a_malformed_entry_is_read_as_a_missing_one_and_rewritten() {
        let redis = TestRedis::start().await;
        let (backend, _clock) = connect_at_start(&redis).await;
        let r = registration("blue");
        backend.register(r.clone()).await.unwrap();
        let good = info_of(4, r.node_id, FIRST_LEASE_END);
        for malformed in [
            "no separator".to_owned(),
            format!("many\u{1f}{}\u{1f}{FIRST_LEASE_END}", r.node_id),
            format!("4\u{1f}{}\u{1f}later", r.node_id),
            format!("4\u{1f}{}", r.node_id),
            String::new(),
        ] {
            redis
                .admin()
                .await
                .hset::<_, _, _, ()>(INFO, r.reg_id.to_string(), &malformed)
                .await
                .unwrap();

            let groups = backend.members(&create(), &r.node_id).await.unwrap();

            assert_eq!(summary(&groups), [(1, 4, 4)], "{malformed:?}");
            assert_eq!(
                info_entries(&redis).await,
                BTreeMap::from([(r.reg_id.to_string(), good.clone())]),
                "{malformed:?}"
            );
        }
    }
}

fn the_op_looked_for() -> OpId {
    "acme.orders.v1.Orders/Cancel".parse().unwrap()
}

const A_PAGE: u32 = 100;

fn page_of(limit: u32) -> NonZeroU32 {
    NonZeroU32::new(limit).unwrap()
}

/// The look for a call that is not terminal reads the index of the calls of the op in flight, and so runs the same
/// commands whatever number of calls of other ops the shard retains after they ended.
#[tokio::test]
async fn the_look_for_a_live_call_of_an_op_runs_the_same_commands_whatever_ended_calls_the_shard_retains()
 {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let r = roomy_registration();
    backend.register(r.clone()).await.unwrap();
    let looked_for = the_op_looked_for();
    assert_eq!(
        backend
            .look_for_live_call(&looked_for, None, page_of(A_PAGE))
            .await
            .unwrap(),
        LiveCallLook::Clear
    );
    let with_none = commands_of(&redis, async {
        backend
            .look_for_live_call(&looked_for, None, page_of(A_PAGE))
            .await
            .unwrap();
    })
    .await;

    for (index, attempt) in run_unlimited(&redis, &backend, &r, RUNNING_ATTEMPTS, "ended")
        .await
        .into_iter()
        .enumerate()
    {
        backend
            .complete(
                &attempt,
                AttemptResult::Ok {
                    result: Bytes::from(format!("done {index}")),
                },
                Next::Final,
            )
            .await
            .unwrap();
    }
    let with_many = commands_of(&redis, async {
        assert_eq!(
            backend
                .look_for_live_call(&looked_for, None, page_of(A_PAGE))
                .await
                .unwrap(),
            LiveCallLook::Clear
        );
    })
    .await;

    assert_eq!(
        with_many, with_none,
        "the look ran other commands with sixty ended calls of another op retained than with none"
    );
}

/// The calls of the op looked for that ended leave the index of the calls in flight, so the look costs what the
/// calls still in flight cost.
#[tokio::test]
async fn the_look_for_a_live_call_of_an_op_runs_the_same_commands_whatever_ended_calls_of_that_op_the_shard_retains()
 {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let r = roomy_registration();
    backend.register(r.clone()).await.unwrap();
    let looked_for = create();
    let with_none = commands_of(&redis, async {
        assert_eq!(
            backend
                .look_for_live_call(&looked_for, None, page_of(A_PAGE))
                .await
                .unwrap(),
            LiveCallLook::Clear
        );
    })
    .await;

    for (index, attempt) in run_unlimited(&redis, &backend, &r, RUNNING_ATTEMPTS, "ended")
        .await
        .into_iter()
        .enumerate()
    {
        backend
            .complete(
                &attempt,
                AttemptResult::Ok {
                    result: Bytes::from(format!("done {index}")),
                },
                Next::Final,
            )
            .await
            .unwrap();
    }
    let with_many = commands_of(&redis, async {
        assert_eq!(
            backend
                .look_for_live_call(&looked_for, None, page_of(A_PAGE))
                .await
                .unwrap(),
            LiveCallLook::Clear
        );
    })
    .await;

    assert_eq!(
        with_many, with_none,
        "the look ran other commands with sixty ended calls of the same op retained than with none"
    );
}

#[tokio::test]
async fn the_look_for_a_live_call_finds_a_call_of_the_op_that_has_not_ended_and_none_of_another_op()
{
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let call = sample_call();
    backend.admit(call.clone()).await.unwrap();

    assert_eq!(
        backend
            .look_for_live_call(&call.op, None, page_of(A_PAGE))
            .await
            .unwrap(),
        LiveCallLook::Found
    );
    assert_eq!(
        backend
            .look_for_live_call(&the_op_looked_for(), None, page_of(A_PAGE))
            .await
            .unwrap(),
        LiveCallLook::Clear
    );
}

#[tokio::test]
async fn the_look_for_a_live_call_goes_on_after_a_page_of_members_whose_calls_are_gone() {
    let redis = TestRedis::start().await;
    let backend = connect(&redis).await;
    let mut ids = Vec::new();
    for _ in 0..3 {
        let call = sample_call();
        backend.admit(call.clone()).await.unwrap();
        let _: () = redis
            .admin()
            .await
            .del(format!("test:call:{}", call.call_id))
            .await
            .unwrap();
        ids.push(call.call_id);
    }
    ids.sort_by_key(ToString::to_string);

    let first = backend
        .look_for_live_call(&create(), None, page_of(2))
        .await
        .unwrap();
    assert_eq!(first, LiveCallLook::More { after: ids[1] });
    let second = backend
        .look_for_live_call(&create(), Some(&ids[1]), page_of(2))
        .await
        .unwrap();

    assert_eq!(second, LiveCallLook::Clear);
}
