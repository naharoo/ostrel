use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_backend::Backend;
use std::collections::BTreeSet;

use ostrel_backend::types::{
    AuditEvent, AuditFilter, CallFilter, Capabilities, ClaimId, ClaimRequest, DispatchSpec,
    LocalClaim, NewCall, NodeInfo, Page, RegFilter, RegRenewal, Registration, RevisionNumber,
    RevisionWrite, Seq, SessionId, SpanId, StreamDirection, StreamItem, StreamRef, SweepKind,
    Target, WrappedDek,
};
use ostrel_gateway_proto::identifiers::{
    AttemptNumber, Branch, CallId, ContractPackage, GroupName, OpId, RegId,
};
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_gateway_proto::ostrel::{Delivery, Dispatch};
use ostrel_proto::ostrel::internal::v1::{CallRecordInit, PolicySnapshot};
use ostrel_values::{DekId, NodeId, Ts};

use super::*;
use crate::schema::SchemaName;
use crate::settings::PostgresSettings;
use crate::test_server::TestServer;

const HALF_A_GIBIBYTE: u64 = 512 * 1024 * 1024;

#[test]
fn with_notifications_on_the_backend_publishes_them() {
    assert_eq!(
        capabilities(true),
        Capabilities {
            native_expiry: false,
            notifications: true,
            durable: true,
            multi_node: true,
            max_value_bytes: HALF_A_GIBIBYTE,
        }
    );
}

#[test]
fn with_notifications_off_the_backend_reports_that_it_publishes_nothing_and_changes_nothing_else() {
    assert_eq!(
        capabilities(false),
        Capabilities {
            native_expiry: false,
            notifications: false,
            durable: true,
            multi_node: true,
            max_value_bytes: HALF_A_GIBIBYTE,
        }
    );
}

fn settings(server: &TestServer) -> PostgresSettings {
    PostgresSettings::new(
        &server.url,
        None,
        SchemaName::new("ostrel").unwrap(),
        NonZeroU32::new(2).unwrap(),
        Duration::from_secs(5),
    )
    .unwrap()
}

#[tokio::test]
async fn the_capabilities_of_a_connected_backend_follow_its_notification_setting() {
    let server = TestServer::start("15-alpine").await.unwrap();

    let on = PostgresBackend::connect(settings(&server)).await.unwrap();
    let off = PostgresBackend::connect(settings(&server).without_notifications())
        .await
        .unwrap();

    assert_eq!(on.capabilities(), &capabilities(true));
    assert_eq!(off.capabilities(), &capabilities(false));
}

fn a_call(op: &OpId) -> NewCall {
    let call_id = CallId::generate();
    NewCall {
        call_id,
        op: op.clone(),
        record: CallRecordInit {
            call_id: call_id.to_string(),
            op_id: op.to_string(),
            contract: op.package().to_string(),
            revision: 1,
            exchange_pattern: ExchangePattern::RequestResponse.into(),
            policy: Some(PolicySnapshot {
                dispatch: Dispatch::Unicast.into(),
                delivery: Delivery::AtMostOnce.into(),
                timeout_ms: 60_000,
                ..PolicySnapshot::default()
            }),
            ..CallRecordInit::default()
        },
        forwarded_token: None,
        timeout: Duration::from_secs(60),
        dispatch_grace: Duration::from_secs(5),
        dedup: None,
        quotas: Vec::new(),
        span_id: SpanId::try_from([1_u8; 8]).unwrap(),
    }
}

/// One call of each method of the groups that are built, so that a session-level setting any of them left behind
/// is seen by the test that reads the session after them.
async fn use_every_group_built(backend: &PostgresBackend) {
    let package: ContractPackage = "acme.orders.v1".parse().unwrap();
    let op: OpId = "acme.orders.v1.Orders/Create".parse().unwrap();
    let node = NodeId::generate();
    let registration = Registration {
        reg_id: RegId::generate(),
        client_id: "client-a".to_owned(),
        session_id: SessionId::try_from("session-a").unwrap(),
        node_id: node,
        group: "default".parse().unwrap(),
        ops: vec![op.clone()],
        capacity: 1,
        labels: std::collections::BTreeMap::new(),
        lease_ttl: Duration::from_secs(30),
        sdk: None,
    };
    let write = RevisionWrite {
        package: package.clone(),
        content_hash: format!("sha256:{:064x}", 1).parse().unwrap(),
        descriptor_set: vec![1].into(),
        pushed_by: "admin".to_owned(),
        forced: false,
        change_summary: String::new(),
    };
    backend.put_revision(write, Seq::from(0)).await.unwrap();
    backend.contracts(Seq::from(0)).await.unwrap();
    backend.revisions(&package).await.unwrap();
    backend
        .revision(&package, RevisionNumber::FIRST)
        .await
        .unwrap();
    backend.register(registration.clone()).await.unwrap();
    backend
        .renew(
            &registration.session_id,
            &[RegRenewal {
                reg_id: registration.reg_id,
                advertised_credits: 1,
            }],
        )
        .await
        .unwrap();
    backend.members(&op, &node).await.unwrap();
    backend
        .registrations(
            RegFilter::default(),
            Page {
                after: None,
                limit: NonZeroU32::MIN,
            },
        )
        .await
        .unwrap();
    backend.cluster_counts().await.unwrap();
    backend.deregister(&registration.reg_id).await.unwrap();
    backend
        .delete_contract(&package, Seq::from(1), &BTreeSet::from([op.clone()]))
        .await
        .unwrap();
    let admitted = a_call(&op);
    backend.admit(admitted.clone()).await.unwrap();
    backend.call(&admitted.call_id).await.unwrap();
    backend
        .node_heartbeat(
            &NodeInfo {
                node_id: node,
                version: "1.0.0".to_owned(),
                started_at: backend.now().await.unwrap(),
                counts: None,
                lease_ends_at: None,
            },
            Duration::from_secs(15),
        )
        .await
        .unwrap();
    backend.nodes().await.unwrap();
    backend
        .acquire_sampler(&node, Duration::from_secs(15))
        .await
        .unwrap();
    backend.release_sampler(&node).await.unwrap();
    backend.node_leave(&node).await.unwrap();
    use_the_call_path(backend, &op).await;
    use_results_streams_keys_and_audit(backend, &op, &admitted.call_id, &node).await;
    for kind in [
        SweepKind::Revisions,
        SweepKind::Registrations,
        SweepKind::Nodes,
        SweepKind::Streams,
        SweepKind::Deks,
        SweepKind::Audit,
    ] {
        backend.sweep(kind, 1).await.unwrap();
    }
}

/// One call of each method that reads a result, keeps a stream, a key or an audit event.
async fn use_results_streams_keys_and_audit(
    backend: &PostgresBackend,
    op: &OpId,
    admitted: &CallId,
    node: &NodeId,
) {
    let now = backend.now().await.unwrap();
    backend.result(admitted).await.unwrap();
    backend
        .branch_results(admitted, &BTreeSet::new())
        .await
        .unwrap();
    backend.call_status(admitted).await.unwrap();
    let mut streaming = a_call(op);
    streaming.record.exchange_pattern = ExchangePattern::Channel.into();
    backend.admit(streaming.clone()).await.unwrap();
    let up = StreamRef {
        call_id: streaming.call_id,
        direction: StreamDirection::Up,
    };
    backend.grant(&up, 2, 10).await.unwrap();
    backend
        .append(
            &up,
            StreamItem::Item {
                seq: 1,
                payload: vec![1_u8].into(),
                charged: 1,
            },
        )
        .await
        .unwrap();
    backend.stream_state(&up).await.unwrap();
    Backend::read(backend, &up, 1, 10).await.unwrap();
    backend.streaming_calls_of(node).await.unwrap();
    let dek = WrappedDek {
        dek_id: DekId::generate().to_string(),
        expires_at_unix_us: now.unix_micros() + 60_000_000,
        ..WrappedDek::default()
    };
    backend.put_dek(dek.clone()).await.unwrap();
    backend.dek(&dek.dek_id.parse().unwrap()).await.unwrap();
    backend
        .append_audit(AuditEvent {
            id: "a1".to_owned(),
            action: "contract.pushed".to_owned(),
            at_unix_us: now.unix_micros(),
            ..AuditEvent::default()
        })
        .await
        .unwrap();
    backend
        .audit(
            AuditFilter::default(),
            Page {
                after: None,
                limit: NonZeroU32::MIN,
            },
        )
        .await
        .unwrap();
}

/// The methods that wait for responders, dispatch, claim and list calls, on a registration that is live.
async fn use_the_call_path(backend: &PostgresBackend, op: &OpId) {
    let now = backend.now().await.unwrap();
    let group: GroupName = "default".parse().unwrap();
    let session = SessionId::try_from("session-b").unwrap();
    let node = NodeId::generate();
    let registration = Registration {
        reg_id: RegId::generate(),
        client_id: "client-b".to_owned(),
        session_id: session.clone(),
        node_id: node,
        group: group.clone(),
        ops: vec![op.clone()],
        capacity: 4,
        labels: std::collections::BTreeMap::new(),
        lease_ttl: Duration::from_secs(30),
        sdk: None,
    };
    backend.register(registration.clone()).await.unwrap();
    backend
        .renew(
            &session,
            &[RegRenewal {
                reg_id: registration.reg_id,
                advertised_credits: 4,
            }],
        )
        .await
        .unwrap();
    let to_group = |span: u8| DispatchSpec {
        target: Target::Group {
            branch: Branch::Unicast,
            group: group.clone(),
            span_id: SpanId::try_from([span; 8]).unwrap(),
        },
        attempt: AttemptNumber::try_from(1).unwrap(),
        queue_expires_at: Ts::try_from(now.unix_micros() + 30_000_000).unwrap(),
        avoid_session: None,
        collect: None,
        prefer: None,
    };
    let waiting = a_call(op);
    backend.admit(waiting.clone()).await.unwrap();
    backend
        .wait_one(
            &waiting.call_id,
            Ts::try_from(now.unix_micros() + 1_000_000).unwrap(),
            None,
        )
        .await
        .unwrap();
    let queued = a_call(op);
    backend.admit(queued.clone()).await.unwrap();
    backend
        .dispatch(&queued.call_id, to_group(2))
        .await
        .unwrap();
    backend
        .claim_invocations(ClaimRequest {
            claim_id: ClaimId::try_from("claim-1").unwrap(),
            reg_id: registration.reg_id,
            session_id: session.clone(),
            node_id: node,
            max: 1,
            lease_ttl: Duration::from_secs(30),
            continuation: None,
        })
        .await
        .unwrap();
    let stepped = a_call(op);
    backend.admit(stepped.clone()).await.unwrap();
    backend
        .dispatch_and_claim(
            &stepped.call_id,
            to_group(3),
            LocalClaim {
                claim_id: ClaimId::try_from("claim-2").unwrap(),
                reg_id: registration.reg_id,
                session_id: session,
                node_id: node,
                lease_ttl: Duration::from_secs(30),
            },
        )
        .await
        .unwrap();
    backend
        .calls(
            CallFilter::default(),
            Page {
                after: None,
                limit: NonZeroU32::MIN,
            },
        )
        .await
        .unwrap();
    backend.dedup_record(op, "client-a", "key-1").await.unwrap();
    backend.cluster_counts().await.unwrap();
    backend.deregister(&registration.reg_id).await.unwrap();
}

/// What a session of the pool holds that a pooler would hand on to the next client of the server session.
#[derive(Debug, PartialEq, Eq)]
struct LeftBehind {
    search_path: String,
    statement_timeout: String,
    /// Prepared statements that are not one function call of the deployment's schema, and the function calls
    /// that are prepared more than once.
    unexpected_prepared: Vec<String>,
    advisory_locks: i64,
    temporary_objects: i64,
    listened_channels: Vec<String>,
}

impl LeftBehind {
    fn nothing() -> Self {
        Self {
            search_path: "\"$user\", public".to_owned(),
            statement_timeout: "0".to_owned(),
            unexpected_prepared: Vec::new(),
            advisory_locks: 0,
            temporary_objects: 0,
            listened_channels: Vec::new(),
        }
    }
}

/// Whether `statement` is `{prefix}name($1, $2, ...)`: a call of a function with only placeholders as arguments,
/// not a read of a table or a view of the schema.
fn is_function_call(statement: &str, prefix: &str) -> bool {
    let Some(call) = statement.strip_prefix(prefix) else {
        return false;
    };
    let Some((name, arguments)) = call.strip_suffix(')').and_then(|call| call.split_once('('))
    else {
        return false;
    };
    let is_name = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    let are_placeholders = arguments.is_empty()
        || arguments.split(", ").all(|argument| {
            argument.strip_prefix('$').is_some_and(|number| {
                !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit())
            })
        });
    is_name && are_placeholders
}

/// The state `session` holds. The prepared statements of the functions are the one thing a pooler is allowed to
/// carry (`PgBouncer` 1.21 and later tracks them): one statement for each function call of `schema`, and every
/// other prepared statement is reported.
async fn left_behind(session: &tokio_postgres::Client, schema: &SchemaName) -> LeftBehind {
    let row = session
        .query_typed(
            "SELECT current_setting('search_path'), current_setting('statement_timeout'), \
             (SELECT count(*) FROM pg_locks WHERE pid = pg_backend_pid() AND locktype = 'advisory'), \
             (SELECT count(*) FROM pg_class WHERE relnamespace = pg_my_temp_schema()), \
             ARRAY(SELECT pg_listening_channels())",
            &[],
        )
        .await
        .unwrap()
        .into_iter()
        .next()
        .unwrap();
    let prepared: Vec<String> = session
        .query_typed("SELECT statement FROM pg_prepared_statements", &[])
        .await
        .unwrap()
        .iter()
        .map(|row| row.get::<_, String>(0))
        .collect();
    let function_call = format!("SELECT * FROM {}.", schema.quoted());
    let mut seen = BTreeSet::new();
    let unexpected_prepared = prepared
        .into_iter()
        .filter(|statement| {
            !is_function_call(statement, &function_call) || !seen.insert(statement.clone())
        })
        .collect();
    LeftBehind {
        search_path: row.get(0),
        statement_timeout: row.get(1),
        unexpected_prepared,
        advisory_locks: row.get(2),
        temporary_objects: row.get(3),
        listened_channels: row.get(4),
    }
}

#[tokio::test]
async fn nothing_the_backend_does_leaves_state_in_the_session_that_a_pooler_would_hand_on() {
    let server = TestServer::start("15-alpine").await.unwrap();
    let backend = PostgresBackend::connect(settings(&server)).await.unwrap();

    backend
        .migrate(ostrel_backend::LAYOUT_VERSION)
        .await
        .unwrap();
    backend.layout_version().await.unwrap();
    backend.now().await.unwrap();
    use_every_group_built(&backend).await;

    let session = backend.pool.connection().await.unwrap();
    let held = session
        .query_typed("SELECT count(*) FROM pg_prepared_statements", &[])
        .await
        .unwrap()
        .first()
        .unwrap()
        .get::<_, i64>(0);
    assert!(
        held > 0,
        "the functions are prepared, so that a call of one parses it once per session"
    );
    assert_eq!(
        left_behind(&session, &backend.schema).await,
        LeftBehind::nothing(),
        "a session holds only the prepared statements of the functions, one for each function"
    );
}

#[tokio::test]
async fn a_session_that_holds_any_state_but_the_prepared_functions_is_reported_as_left_behind() {
    let server = TestServer::start("15-alpine").await.unwrap();
    let backend = PostgresBackend::connect(settings(&server)).await.unwrap();
    let session = backend.pool.connection().await.unwrap();
    assert_eq!(
        left_behind(&session, &backend.schema).await,
        LeftBehind::nothing(),
        "the session is clean before anything is planted"
    );

    for planted in [
        "SET statement_timeout = 5000",
        "SET search_path = public",
        "CREATE TEMPORARY TABLE planted (id int)",
        "SELECT pg_advisory_lock(7)",
        "LISTEN planted",
        "PREPARE planted AS SELECT 1",
    ] {
        session.batch_execute(planted).await.unwrap();
        assert_ne!(
            left_behind(&session, &backend.schema).await,
            LeftBehind::nothing(),
            "{planted} goes unreported"
        );
        session.batch_execute("DISCARD ALL").await.unwrap();
        assert_eq!(
            left_behind(&session, &backend.schema).await,
            LeftBehind::nothing(),
            "{planted} is still held after DISCARD ALL"
        );
    }
}

#[tokio::test]
async fn a_function_prepared_twice_in_a_session_is_reported_as_left_behind() {
    let server = TestServer::start("15-alpine").await.unwrap();
    let backend = PostgresBackend::connect(settings(&server)).await.unwrap();
    backend
        .migrate(ostrel_backend::LAYOUT_VERSION)
        .await
        .unwrap();
    let session = backend.pool.connection().await.unwrap();
    let statement = format!("SELECT * FROM {}.backend_now()", backend.schema.quoted());

    let _first = session.prepare(&statement).await.unwrap();
    let once = left_behind(&session, &backend.schema).await;
    let _second = session.prepare(&statement).await.unwrap();
    let twice = left_behind(&session, &backend.schema).await;

    assert_eq!(once, LeftBehind::nothing(), "a function prepared once");
    assert_eq!(twice.unexpected_prepared, [statement]);
}

#[tokio::test]
async fn a_table_read_prepared_in_the_schema_is_reported_as_left_behind() {
    let server = TestServer::start("15-alpine").await.unwrap();
    let backend = PostgresBackend::connect(settings(&server)).await.unwrap();
    backend
        .migrate(ostrel_backend::LAYOUT_VERSION)
        .await
        .unwrap();
    let session = backend.pool.connection().await.unwrap();
    let statement = format!("SELECT * FROM {}.meta", backend.schema.quoted());

    let _prepared = session.prepare(&statement).await.unwrap();

    assert_eq!(
        left_behind(&session, &backend.schema)
            .await
            .unexpected_prepared,
        [statement]
    );
}

#[tokio::test]
async fn a_statement_runs_under_the_command_timeout_of_its_own_transaction_only() {
    let server = TestServer::start("15-alpine").await.unwrap();
    let backend = PostgresBackend::connect(settings(&server)).await.unwrap();
    let mut connection = backend.pool.connection().await.unwrap();

    let transaction = backend
        .pool
        .bounded_transaction(&mut connection)
        .await
        .unwrap();
    let inside = transaction
        .query_typed("SELECT current_setting('statement_timeout')", &[])
        .await
        .unwrap()
        .first()
        .unwrap()
        .get::<_, String>(0);
    transaction.commit().await.unwrap();
    let after = connection
        .query_typed("SELECT current_setting('statement_timeout')", &[])
        .await
        .unwrap()
        .first()
        .unwrap()
        .get::<_, String>(0);

    assert_eq!(inside, "5s");
    assert_eq!(after, "0");
}
