//! What each way of reaching the server (the six variants of the conformance runs) is, besides the catalogue:
//! the privileges of the least-privilege role, what a pooler is told, and that the database's clock is read
//! through every variant.

use std::collections::BTreeSet;
use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::Duration;

use ostrel_backend::conformance::BackendFactory;
use ostrel_backend::types::{
    AttemptProgress, AttemptResult, CallFilter, CallSelector, CancelRequest, ClaimId, ClaimRequest,
    DispatchSpec, DispatchedClaim, ExpiryId, ExpiryKind, Invocation, LocalClaim, Next, NodeInfo,
    Page, RegFilter, RegRenewal, Registration, Resolve, ResolveReason, ResolveTarget,
    RevisionNumber, Seq, SpanId, SweepKind, Target,
};
use ostrel_backend::{Backend, BoxError, LAYOUT_VERSION, ManualClock};
use ostrel_backend_postgres::PostgresBackend;
use ostrel_gateway_proto::identifiers::{AttemptNumber, Branch, ContractPackage, GroupName, OpId};
use ostrel_values::{NodeId, Ts};

use crate::PostgresFactory;
use crate::admission::call;
use crate::contention::{op, package, registration, write};
use crate::support::{self, NEWEST, Running, SERVING_ROLE, Variant};

async fn privilege_of_the_serving_role(
    admin_url: &str,
    privilege: &str,
) -> Result<String, BoxError> {
    support::ask(
        admin_url,
        &format!(
            "SELECT has_database_privilege('{SERVING_ROLE}', 'postgres', '{privilege}')::text"
        ),
    )
    .await
}

#[tokio::test]
async fn the_least_privilege_role_may_connect_to_the_database_and_hold_nothing_else_on_it() {
    let running = support::start(Variant::LeastPrivilege, NEWEST)
        .await
        .unwrap();

    let held = [
        privilege_of_the_serving_role(running.admin_url(), "CONNECT")
            .await
            .unwrap(),
        privilege_of_the_serving_role(running.admin_url(), "CREATE")
            .await
            .unwrap(),
        privilege_of_the_serving_role(running.admin_url(), "TEMPORARY")
            .await
            .unwrap(),
    ];

    assert_eq!(
        held,
        ["true", "false", "false"],
        "CONNECT, CREATE, TEMPORARY"
    );
}

/// What the database's clock said before and after the Backend read the time, and what the Backend answered, in
/// microseconds.
async fn database_clock_around_a_read(variant: Variant) -> Result<[i64; 3], BoxError> {
    let running = support::start(variant, NEWEST).await?;
    let schema = format!("clock_{}", uuid::Uuid::now_v7().simple());
    running.prepare_schema(&schema).await?;
    let backend = PostgresBackend::connect(running.settings(&schema)?).await?;
    let database_clock = || {
        support::ask(
            running.admin_url(),
            "SELECT (extract(epoch FROM clock_timestamp()) * 1000000)::bigint::text",
        )
    };

    let before = database_clock().await?.parse()?;
    let read = backend.now().await?.unix_micros();
    let after = database_clock().await?.parse()?;
    Ok([before, read, after])
}

macro_rules! database_clock_tests {
    ($($name:ident: $variant:ident,)*) => {$(
        #[tokio::test]
        async fn $name() {
            let [before, read, after] = database_clock_around_a_read(Variant::$variant)
                .await
                .unwrap();

            assert!(
                (before..=after).contains(&read),
                "the Backend time {read} lies between the database clock's {before} and {after}"
            );
        }
    )*};
}

database_clock_tests! {
    the_database_clock_is_read_on_a_plain_server: Plain,
    the_database_clock_is_read_over_tls: Tls,
    the_database_clock_is_read_as_the_least_privilege_role: LeastPrivilege,
    the_database_clock_is_read_through_pgbouncer: PgBouncer,
    the_database_clock_is_read_through_pgbouncer_with_a_direct_listen_url: PgBouncerWithDirectListenUrl,
}

async fn capabilities_of_the_factory_built_backend(variant: Variant) -> Result<bool, BoxError> {
    let start = Ts::try_from(1_i64)?;
    let backend = PostgresFactory::new(variant, NEWEST)
        .create(Arc::new(ManualClock::new(start)))
        .await?;
    Ok(backend.capabilities().notifications)
}

#[tokio::test]
async fn through_pgbouncer_in_transaction_mode_the_backend_publishes_no_notifications() {
    assert!(
        !capabilities_of_the_factory_built_backend(Variant::PgBouncer)
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn through_pgbouncer_with_a_direct_listen_url_the_backend_publishes_notifications() {
    assert!(
        capabilities_of_the_factory_built_backend(Variant::PgBouncerWithDirectListenUrl)
            .await
            .unwrap()
    );
}

/// Every method the Backend has built so far, in a way that takes each of its locks and settings.
async fn use_every_built_method(backend: &PostgresBackend) -> Result<(), BoxError> {
    let now = backend.now().await?;
    let package = package()?;
    let op = op()?;
    let responder = registration(NodeId::generate())?;
    backend.put_revision(write(1)?, Seq::from(0)).await?;
    backend.contracts(Seq::from(0)).await?;
    backend.revisions(&package).await?;
    backend.revision(&package, RevisionNumber::FIRST).await?;
    backend.register(responder.clone()).await?;
    backend
        .renew(
            &responder.session_id,
            &[RegRenewal {
                reg_id: responder.reg_id,
                advertised_credits: 4,
            }],
        )
        .await?;
    backend.members(&op, &responder.node_id).await?;
    backend
        .registrations(
            RegFilter::default(),
            Page {
                after: None,
                limit: NonZeroU32::MIN,
            },
        )
        .await?;
    backend.cluster_counts().await?;
    let node = NodeInfo {
        node_id: responder.node_id,
        version: "1.0.0".to_owned(),
        started_at: now,
        counts: None,
        lease_ends_at: None,
    };
    backend
        .node_heartbeat(&node, Duration::from_secs(15))
        .await?;
    backend.nodes().await?;
    backend
        .acquire_sampler(&node.node_id, Duration::from_secs(15))
        .await?;
    backend.release_sampler(&node.node_id).await?;
    use_every_call_method(backend, &responder, now).await?;
    backend.deregister(&responder.reg_id).await?;
    sweep_and_leave(backend, &package, &op, &node).await
}

async fn finish_claimed(
    backend: &PostgresBackend,
    responder: &Registration,
    invocations: &[Invocation],
) -> Result<(), BoxError> {
    for invocation in invocations {
        backend
            .progress(&[AttemptProgress {
                attempt_ref: invocation.attempt_ref.clone(),
                session_id: responder.session_id.clone(),
                node_id: responder.node_id,
                lease_ttl: Duration::from_secs(30),
                progress: None,
            }])
            .await?;
        backend
            .resolve(Resolve {
                reason: ResolveReason::Deadline,
                target: ResolveTarget::Call(invocation.attempt_ref.call_id),
                next: Next::Final,
            })
            .await?;
        backend
            .complete(
                &invocation.attempt_ref,
                AttemptResult::Ok {
                    result: bytes::Bytes::from_static(b"done"),
                },
                Next::Final,
            )
            .await?;
    }
    Ok(())
}

async fn use_every_call_method(
    backend: &PostgresBackend,
    responder: &Registration,
    now: Ts,
) -> Result<(), BoxError> {
    let micros = now.unix_micros();
    let later = |seconds: i64| Ts::try_from(micros + seconds * 1_000_000);
    let op = op()?;
    let to_group = |span: u8| -> Result<DispatchSpec, BoxError> {
        Ok(DispatchSpec {
            target: Target::Group {
                branch: Branch::Unicast,
                group: "default".parse::<GroupName>()?,
                span_id: SpanId::try_from([span; 8])?,
            },
            attempt: AttemptNumber::try_from(1)?,
            queue_expires_at: later(30)?,
            avoid_session: None,
            collect: None,
            prefer: None,
        })
    };
    let admitted = || -> Result<_, BoxError> {
        let mut new = call(None)?;
        new.timeout = Duration::from_secs(60);
        Ok(new)
    };
    let waiting = admitted()?;
    backend.admit(waiting.clone()).await?;
    backend.wait_one(&waiting.call_id, later(1)?, None).await?;
    let queued = admitted()?;
    backend.admit(queued.clone()).await?;
    backend.dispatch(&queued.call_id, to_group(2)?).await?;
    let claimed = backend
        .claim_invocations(ClaimRequest {
            claim_id: ClaimId::try_from("claim-1")?,
            reg_id: responder.reg_id,
            session_id: responder.session_id.clone(),
            node_id: responder.node_id,
            max: 1,
            lease_ttl: Duration::from_secs(30),
            continuation: None,
        })
        .await?;
    finish_claimed(backend, responder, &claimed.invocations).await?;
    let stepped = admitted()?;
    backend.admit(stepped.clone()).await?;
    let stepped_claim = backend
        .dispatch_and_claim(
            &stepped.call_id,
            to_group(3)?,
            LocalClaim {
                claim_id: ClaimId::try_from("claim-2")?,
                reg_id: responder.reg_id,
                session_id: responder.session_id.clone(),
                node_id: responder.node_id,
                lease_ttl: Duration::from_secs(30),
            },
        )
        .await?;
    if let DispatchedClaim::Claimed { invocation, .. } = &stepped_claim {
        backend
            .cancel(
                CallSelector::CallId(invocation.attempt_ref.call_id),
                CancelRequest {
                    reason: "no longer wanted".to_owned(),
                    by: "test".to_owned(),
                },
            )
            .await?;
    }
    backend.call(&stepped.call_id).await?;
    backend
        .calls(
            CallFilter::default(),
            Page {
                after: None,
                limit: NonZeroU32::MIN,
            },
        )
        .await?;
    backend.dedup_record(&op, "client-a", "key-1").await?;
    Ok(())
}

async fn sweep_and_leave(
    backend: &PostgresBackend,
    package: &ContractPackage,
    op: &OpId,
    node: &NodeInfo,
) -> Result<(), BoxError> {
    backend
        .delete_contract(package, Seq::from(1), &BTreeSet::from([op.clone()]))
        .await?;
    for kind in [
        SweepKind::Revisions,
        SweepKind::Registrations,
        SweepKind::Nodes,
        SweepKind::Calls,
        SweepKind::Results,
        SweepKind::Dedup,
        SweepKind::Quotas,
    ] {
        backend.sweep(kind, 1).await?;
    }
    backend.node_leave(&node.node_id).await?;
    use_every_expiry_method(backend).await
}

/// A claim of each kind of entry that is due, kept and given up, and one acknowledged, so that the settings and
/// locks of the functions that make them are all taken.
async fn use_every_expiry_method(backend: &PostgresBackend) -> Result<(), BoxError> {
    let held = ClaimId::try_from("reaper-held")?;
    let released = ClaimId::try_from("reaper-released")?;
    let ttl = Duration::from_secs(30);
    let claimed = backend
        .claim_expired(held.clone(), ExpiryKind::NodeLease, 10, ttl)
        .await?;
    backend
        .claim_expired(held.clone(), ExpiryKind::NodeLease, 10, ttl)
        .await?;
    let ids: Vec<ExpiryId> = claimed.iter().map(|entry| entry.id().clone()).collect();
    backend
        .ack_expired(ExpiryKind::NodeLease, &held, &ids)
        .await?;
    backend
        .claim_expired(released.clone(), ExpiryKind::Dispatch, 10, ttl)
        .await?;
    backend
        .release_expired(ExpiryKind::Dispatch, &released)
        .await?;
    Ok(())
}

/// What the one server session of `PgBouncer` (a pool of one) says about itself after the backend used it.
async fn the_server_session_after_the_backend_used_it(
    running: &Running,
) -> Result<[String; 3], BoxError> {
    let schema = format!("session_{}", uuid::Uuid::now_v7().simple());
    let backend = PostgresBackend::connect(running.settings(&schema)?).await?;
    backend.migrate(LAYOUT_VERSION).await?;
    backend.layout_version().await?;
    use_every_built_method(&backend).await?;
    let ask = |sql: &'static str| support::ask(running.node_url(), sql);
    Ok([
        ask("SELECT current_setting('statement_timeout')").await?,
        ask("SELECT current_setting('search_path')").await?,
        ask("SELECT count(*)::text FROM pg_locks WHERE pid = pg_backend_pid() AND locktype = 'advisory'")
            .await?,
    ])
}

macro_rules! pooler_session_tests {
    ($($name:ident: $variant:ident,)*) => {$(
        #[tokio::test]
        async fn $name() {
            let running = support::start(Variant::$variant, NEWEST).await.unwrap();

            let session = the_server_session_after_the_backend_used_it(&running)
                .await
                .unwrap();

            assert_eq!(
                session,
                ["0", "\"$user\", public", "0"],
                "statement_timeout, search_path, advisory locks"
            );
        }
    )*};
}

pooler_session_tests! {
    the_one_server_session_of_pgbouncer_keeps_nothing_the_backend_set: PgBouncer,
    the_one_server_session_of_pgbouncer_with_a_direct_listen_url_keeps_nothing_the_backend_set: PgBouncerWithDirectListenUrl,
}

/// A function prepared on one server session of `PgBouncer` is executed on another: a second client holds the
/// only session the node has used in an open transaction, so the node's next call of the functions it prepared
/// there can only run on a session that never saw their Parse. It is answered because `PgBouncer` (1.21 and later,
/// `MAX_PREPARED_STATEMENTS` above zero) prepares the statement on the session it hands the call to.
#[tokio::test]
async fn a_function_prepared_on_one_server_session_is_executed_on_another_through_pgbouncer()
-> Result<(), BoxError> {
    const TWO_SERVER_SESSIONS: u32 = 2;
    let running =
        support::start_with_pool_size(Variant::PgBouncer, NEWEST, TWO_SERVER_SESSIONS).await?;
    let schema = format!("moved_{}", uuid::Uuid::now_v7().simple());
    let backend = PostgresBackend::connect(running.settings(&schema)?).await?;
    backend.migrate(LAYOUT_VERSION).await?;
    let sampler = NodeId::generate();
    backend.release_sampler(&sampler).await?;
    backend.cluster_counts().await?;

    let pooler = running
        .pooler_address()
        .ok_or("the variant has no pooler")?;
    let server_sessions = support::ask(
        running.admin_url(),
        &format!(
            "SELECT count(*) FROM pg_stat_activity \
             WHERE backend_type = 'client backend' AND client_addr = '{pooler}'"
        ),
    )
    .await?;
    assert_eq!(
        server_sessions, "1",
        "the node has used one server session of PgBouncer before the pinner holds it"
    );

    let (pinner, connection) =
        tokio_postgres::connect(running.node_url(), tokio_postgres::NoTls).await?;
    let driver = tokio::spawn(connection);
    pinner.batch_execute("BEGIN").await?;
    pinner.simple_query("SELECT 1").await?;
    let held = support::first_column(
        &pinner
            .simple_query("SELECT count(*) FROM pg_prepared_statements")
            .await?,
    )?;
    assert_ne!(
        held, "0",
        "the server session the pinner holds is the one that holds the statements the node prepared"
    );

    let again = async {
        backend.release_sampler(&sampler).await?;
        backend.cluster_counts().await?;
        Ok::<(), ostrel_backend::BackendError>(())
    }
    .await;
    pinner.batch_execute("ROLLBACK").await?;
    drop(pinner);
    drop(driver.await);

    assert!(
        again.is_ok(),
        "the functions prepared on the first server session, called while it is held: {again:?}"
    );
    Ok(())
}

#[tokio::test]
async fn the_test_clock_setting_ends_with_the_transaction_that_set_it() {
    let running = support::start(Variant::PgBouncer, NEWEST).await.unwrap();
    let schema = format!("session_{}", uuid::Uuid::now_v7().simple());
    let backend = PostgresBackend::connect_with_clock(
        running.settings(&schema).unwrap(),
        Arc::new(ManualClock::new(
            Ts::try_from(1_700_000_000_000_000).unwrap(),
        )),
    )
    .await
    .unwrap();
    backend.migrate(LAYOUT_VERSION).await.unwrap();
    backend
        .put_revision(write(1).unwrap(), Seq::from(0))
        .await
        .unwrap();

    let left_behind = support::ask(
        running.node_url(),
        "SELECT coalesce(nullif(current_setting('ostrel.test_now', true), ''), 'unset')",
    )
    .await
    .unwrap();

    assert_eq!(
        left_behind, "unset",
        "the one server session of the pooler holds no reading of the test clock after the call that set it"
    );
}
