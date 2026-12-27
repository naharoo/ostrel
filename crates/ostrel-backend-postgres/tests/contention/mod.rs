//! The transitions that contend, each held open at the point where the rival lands: a transaction on a second
//! connection is the gate, and it is released on the condition that the call under test waits for it. A
//! deadlock and a serialization failure are made real, and each leaves nothing written.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use crate::support::{self, NEWEST, Running, Variant};
use ostrel_backend::types::{
    ContractChange, ContractDeletion, LeaseState, PutRevision, RegFilter, RegRenewal, Registration,
    RevisionWrite, SamplerLease, Seq, SessionId,
};
use ostrel_backend::{Backend, BackendError, BoxError, Clock, LAYOUT_VERSION, ManualClock};
use ostrel_backend_postgres::{PostgresBackend, PostgresBackendError};
use ostrel_gateway_proto::identifiers::{ContractPackage, GroupName, OpId, RegId};
use ostrel_values::{NodeId, Ts};
use tokio::task::JoinHandle;
use tokio_postgres::{Client, NoTls};

/// How long a condition of the server is waited for before the test is called hung.
pub(crate) const CONDITION_WITHIN: Duration = Duration::from_secs(60);
const PACKAGE: &str = "acme.orders.v1";
pub(crate) const OP: &str = "acme.orders.v1.Orders/Create";

pub(crate) fn package() -> Result<ContractPackage, BoxError> {
    Ok(PACKAGE.parse()?)
}

pub(crate) fn op() -> Result<OpId, BoxError> {
    Ok(OP.parse()?)
}

pub(crate) fn write(content: u64) -> Result<RevisionWrite, BoxError> {
    Ok(RevisionWrite {
        package: package()?,
        content_hash: format!("sha256:{content:064x}").parse()?,
        descriptor_set: content.to_be_bytes().to_vec().into(),
        pushed_by: "admin".to_owned(),
        forced: false,
        change_summary: format!("pushed {content}"),
    })
}

pub(crate) fn registration(node_id: NodeId) -> Result<Registration, BoxError> {
    Ok(Registration {
        reg_id: RegId::generate(),
        client_id: "client-a".to_owned(),
        session_id: SessionId::try_from("session-a")?,
        node_id,
        group: "default".parse::<GroupName>()?,
        ops: vec![op()?],
        capacity: 4,
        labels: std::collections::BTreeMap::new(),
        lease_ttl: Duration::from_secs(30),
        sdk: None,
    })
}

/// A node on its own schema of a fresh server, with the clock it runs on, and the administrator's gates.
pub(crate) struct Rig {
    pub(crate) running: Running,
    pub(crate) schema: String,
    pub(crate) clock: Arc<ManualClock>,
    pub(crate) backend: Arc<PostgresBackend>,
}

pub(crate) async fn rig(command_timeout: Duration) -> Result<Rig, BoxError> {
    rig_on(
        support::start(Variant::Plain, NEWEST).await?,
        command_timeout,
    )
    .await
}

async fn rig_on(running: Running, command_timeout: Duration) -> Result<Rig, BoxError> {
    let schema = format!("contention_{}", uuid::Uuid::now_v7().simple());
    let clock = Arc::new(ManualClock::new(Ts::try_from(1_700_000_000_000_000)?));
    let backend = PostgresBackend::connect_with_clock(
        running.settings_within(&schema, command_timeout)?,
        Arc::clone(&clock),
    )
    .await?;
    backend.migrate(LAYOUT_VERSION).await?;
    Ok(Rig {
        running,
        schema,
        clock,
        backend: Arc::new(backend),
    })
}

/// A connection of the administrator, whose open transaction holds a point of the transition open.
pub(crate) struct Gate {
    pub(crate) pid: i32,
    pub(crate) client: Client,
    _driver: JoinHandle<()>,
}

impl Rig {
    /// A connection of the administrator whose open transaction holds a point of the transition open.
    pub(crate) async fn gate(&self) -> Result<Gate, BoxError> {
        let gate = self.connection().await?;
        gate.client
            .batch_execute(&format!(
                "BEGIN ISOLATION LEVEL READ COMMITTED; \
                 SELECT set_config('ostrel.test_now', '{}', true)",
                self.clock.now().unix_micros()
            ))
            .await?;
        Ok(gate)
    }

    /// A connection of the administrator that never opens a transaction: the server snapshots the activity view
    /// once for each transaction, so a watcher inside one would read the first state it saw for ever.
    pub(crate) async fn watcher(&self) -> Result<Gate, BoxError> {
        self.connection().await
    }

    pub(crate) async fn connection(&self) -> Result<Gate, BoxError> {
        let (client, connection) = tokio_postgres::connect(self.running.admin_url(), NoTls).await?;
        let driver = tokio::spawn(async move {
            drop(connection.await);
        });
        let pid = client
            .query_typed("SELECT pg_backend_pid()", &[])
            .await?
            .first()
            .ok_or("no pid")?
            .get::<_, i32>(0);
        Ok(Gate {
            pid,
            client,
            _driver: driver,
        })
    }

    /// The number of sessions of the server that wait for a lock in a call of `function`.
    pub(crate) async fn waiting_in(&self, admin: &Gate, function: &str) -> Result<i64, BoxError> {
        let rows = admin
            .client
            .query_typed(
                &format!(
                    "SELECT count(*) FROM pg_stat_activity WHERE wait_event_type = 'Lock' \
                     AND pid <> pg_backend_pid() AND strpos(query, '.{function}(') > 0"
                ),
                &[],
            )
            .await?;
        Ok(rows.first().ok_or("no row")?.get::<_, i64>(0))
    }

    pub(crate) async fn until_waiting_in<T: std::fmt::Debug>(
        &self,
        watcher: &Gate,
        function: &str,
        call: &mut JoinHandle<T>,
    ) -> Result<(), BoxError> {
        let waiting = tokio::time::timeout(CONDITION_WITHIN, async {
            while self.waiting_in(watcher, function).await? < 1 {
                if call.is_finished() {
                    let result = (&mut *call).await;
                    return Err::<(), BoxError>(
                        format!("the call to {function} ended without waiting: {result:?}").into(),
                    );
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            Ok::<(), BoxError>(())
        })
        .await;
        if waiting.is_ok() {
            return waiting?;
        }
        let seen = watcher
            .client
            .query_typed(
                "SELECT pid || ' ' || state || ' ' || coalesce(wait_event_type, '-') || '/' || coalesce(wait_event, '-') || ' ' || left(query, 120) \
                 FROM pg_stat_activity WHERE backend_type = 'client backend'",
                &[],
            )
            .await?;
        let seen: Vec<String> = seen.iter().map(|row| row.get::<_, String>(0)).collect();
        Err(format!("no session waited for a lock in {function}; the sessions (the watcher is {}): {seen:#?}", watcher.pid).into())
    }

    /// Until a session waits for a lock in a call of `function` or the call has ended: for a call whose waiting
    /// is what the test asks about, where a call that never waited is told by what it answered.
    pub(crate) async fn until_waiting_or_ended<T>(
        &self,
        watcher: &Gate,
        function: &str,
        call: &JoinHandle<T>,
    ) -> Result<(), BoxError> {
        tokio::time::timeout(CONDITION_WITHIN, async {
            while self.waiting_in(watcher, function).await? < 1 && !call.is_finished() {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            Ok::<(), BoxError>(())
        })
        .await?
    }

    pub(crate) fn sql(&self, function: &str, arguments: &str) -> String {
        format!("SELECT * FROM \"{}\".{function}({arguments})", self.schema)
    }

    pub(crate) async fn count(&self, sql: &str) -> Result<i64, BoxError> {
        let (client, connection) = tokio_postgres::connect(self.running.admin_url(), NoTls).await?;
        let driver = tokio::spawn(connection);
        let rows = client.query_typed(sql, &[]).await?;
        drop(client);
        drop(driver.await);
        Ok(rows.first().ok_or("no row")?.get::<_, i64>(0))
    }
}

pub(crate) async fn done<T>(task: JoinHandle<T>) -> Result<T, BoxError> {
    Ok(tokio::time::timeout(CONDITION_WITHIN, task).await??)
}

#[tokio::test]
async fn a_push_that_waited_for_the_sequence_decides_on_the_sequence_it_found_after_the_wait() {
    let rig = rig(Duration::from_secs(30)).await.unwrap();
    let gate = rig.gate().await.unwrap();
    let watcher = rig.watcher().await.unwrap();
    gate.client
        .batch_execute(&format!(
            "UPDATE \"{}\".contract_seq SET seq = 5",
            rig.schema
        ))
        .await
        .unwrap();
    let mut push = {
        let backend = Arc::clone(&rig.backend);
        tokio::spawn(async move { backend.put_revision(write(1).unwrap(), Seq::from(0)).await })
    };
    rig.until_waiting_in(&watcher, "put_revision", &mut push)
        .await
        .unwrap();

    gate.client.batch_execute("COMMIT").await.unwrap();

    assert_eq!(
        done(push).await.unwrap().unwrap(),
        PutRevision::SeqMismatch {
            current: Seq::from(5)
        }
    );
    assert_eq!(
        rig.backend.revisions(&package().unwrap()).await.unwrap(),
        Vec::new()
    );
    assert_eq!(
        rig.backend.contracts(Seq::from(0)).await.unwrap().seq,
        Seq::from(5)
    );
}

#[tokio::test]
async fn a_deletion_that_waited_for_a_registration_in_flight_finds_the_op_in_use() {
    let rig = rig(Duration::from_secs(30)).await.unwrap();
    rig.backend
        .put_revision(write(1).unwrap(), Seq::from(0))
        .await
        .unwrap();
    let gate = rig.gate().await.unwrap();
    let watcher = rig.watcher().await.unwrap();
    gate.client
        .batch_execute(&rig.sql(
            "register",
            &format!(
                "'reg-in-flight', 'client-a', 'session-a', '{}', 'default', ARRAY['{OP}'], 4, \
                 ARRAY[]::text[], ARRAY[]::text[], 30000000, NULL",
                NodeId::generate()
            ),
        ))
        .await
        .unwrap();
    let mut deletion = {
        let backend = Arc::clone(&rig.backend);
        tokio::spawn(async move {
            backend
                .delete_contract(
                    &package().unwrap(),
                    Seq::from(1),
                    &BTreeSet::from([op().unwrap()]),
                )
                .await
        })
    };
    rig.until_waiting_in(&watcher, "delete_contract", &mut deletion)
        .await
        .unwrap();

    gate.client.batch_execute("COMMIT").await.unwrap();

    assert_eq!(
        done(deletion).await.unwrap().unwrap(),
        ContractDeletion::InUse {
            ops: BTreeSet::from([op().unwrap()])
        }
    );
    assert_eq!(
        rig.backend
            .revisions(&package().unwrap())
            .await
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn a_registration_that_waited_for_a_deletion_in_flight_registers_after_it() {
    let rig = rig(Duration::from_secs(30)).await.unwrap();
    rig.backend
        .put_revision(write(1).unwrap(), Seq::from(0))
        .await
        .unwrap();
    let gate = rig.gate().await.unwrap();
    let watcher = rig.watcher().await.unwrap();
    gate.client
        .batch_execute(&rig.sql("delete_contract", &format!("'{PACKAGE}', 1, ARRAY['{OP}']")))
        .await
        .unwrap();
    let responder = registration(NodeId::generate()).unwrap();
    let mut registering = {
        let backend = Arc::clone(&rig.backend);
        let responder = responder.clone();
        tokio::spawn(async move { backend.register(responder).await })
    };
    rig.until_waiting_in(&watcher, "register", &mut registering)
        .await
        .unwrap();

    gate.client.batch_execute("COMMIT").await.unwrap();

    assert_eq!(done(registering).await.unwrap().unwrap(), responder.reg_id);
    let changes = rig.backend.contracts(Seq::from(0)).await.unwrap();
    assert_eq!(
        changes.changes,
        vec![ContractChange::Deleted(package().unwrap())],
        "the deletion was decided before the registration, which then saw nothing to refuse"
    );
    let listed = rig
        .backend
        .registrations(
            RegFilter::default(),
            ostrel_backend::types::Page {
                after: None,
                limit: std::num::NonZeroU32::MIN,
            },
        )
        .await
        .unwrap();
    assert_eq!(listed.items.len(), 1);
}

#[tokio::test]
async fn a_deletion_that_came_after_a_renewal_waiting_for_the_registration_row_finds_the_lease_it_extended()
 {
    let rig = rig(Duration::from_secs(30)).await.unwrap();
    rig.backend
        .put_revision(write(1).unwrap(), Seq::from(0))
        .await
        .unwrap();
    let responder = registration(NodeId::generate()).unwrap();
    rig.backend.register(responder.clone()).await.unwrap();
    let start = rig.clock.now().unix_micros();
    let gate = rig.gate().await.unwrap();
    let watcher = rig.watcher().await.unwrap();
    gate.client
        .batch_execute(&format!(
            "SELECT 1 FROM \"{}\".registrations WHERE reg_id = '{}' FOR UPDATE",
            rig.schema, responder.reg_id
        ))
        .await
        .unwrap();
    rig.clock.advance(Duration::from_secs(25)).unwrap();
    let mut renewing = {
        let backend = Arc::clone(&rig.backend);
        let responder = responder.clone();
        tokio::spawn(async move {
            backend
                .renew(
                    &responder.session_id,
                    &[RegRenewal {
                        reg_id: responder.reg_id,
                        advertised_credits: 1,
                    }],
                )
                .await
        })
    };
    rig.until_waiting_in(&watcher, "renew", &mut renewing)
        .await
        .unwrap();
    rig.clock.advance(Duration::from_secs(6)).unwrap();
    let deletion = {
        let backend = Arc::clone(&rig.backend);
        tokio::spawn(async move {
            backend
                .delete_contract(
                    &package().unwrap(),
                    Seq::from(1),
                    &BTreeSet::from([op().unwrap()]),
                )
                .await
        })
    };
    rig.until_waiting_or_ended(&watcher, "delete_contract", &deletion)
        .await
        .unwrap();

    gate.client.batch_execute("COMMIT").await.unwrap();

    assert_eq!(
        done(renewing).await.unwrap().unwrap(),
        vec![LeaseState::Ok {
            expires_at: Ts::try_from(start + 25_000_000 + 30_000_000).unwrap()
        }]
    );
    assert_eq!(
        done(deletion).await.unwrap().unwrap(),
        ContractDeletion::InUse {
            ops: BTreeSet::from([op().unwrap()])
        },
        "the renewal extended the lease before the deletion read it, so the op is in use; a deletion that judged \
         the lease lapsed from a row it did not lock would leave a live lease on a deleted contract"
    );
}

#[tokio::test]
async fn a_deletion_removes_the_registrations_of_its_ops_whose_leases_lapsed() {
    let rig = rig(Duration::from_secs(30)).await.unwrap();
    rig.backend
        .put_revision(write(1).unwrap(), Seq::from(0))
        .await
        .unwrap();
    rig.backend
        .register(registration(NodeId::generate()).unwrap())
        .await
        .unwrap();
    rig.clock.advance(Duration::from_secs(31)).unwrap();

    let deletion = rig
        .backend
        .delete_contract(
            &package().unwrap(),
            Seq::from(1),
            &BTreeSet::from([op().unwrap()]),
        )
        .await
        .unwrap();

    assert!(
        matches!(
            deletion,
            ContractDeletion::Decided(PutRevision::Written { .. })
        ),
        "{deletion:?}"
    );
    let registrations = format!("SELECT count(*) FROM \"{}\".registrations", rig.schema);
    let registrations = rig.count(&registrations).await.unwrap();
    let ops = format!("SELECT count(*) FROM \"{}\".registration_ops", rig.schema);
    let ops = rig.count(&ops).await.unwrap();
    assert_eq!(
        (registrations, ops),
        (0, 0),
        "a lapsed lease on a deleted contract's op is gone with the contract, so a renewal that is still waiting \
         for its row finds nothing to extend"
    );
}

#[tokio::test]
async fn a_session_waiting_in_deregister_is_not_counted_as_waiting_in_register() {
    let rig = rig(Duration::from_secs(30)).await.unwrap();
    let responder = registration(NodeId::generate()).unwrap();
    rig.backend.register(responder.clone()).await.unwrap();
    let gate = rig.gate().await.unwrap();
    let watcher = rig.watcher().await.unwrap();
    gate.client
        .batch_execute(&format!(
            "SELECT pg_advisory_xact_lock(hashtextextended('\"{}\".reg:{}', 0))",
            rig.schema, responder.reg_id
        ))
        .await
        .unwrap();
    let mut deregistering = {
        let backend = Arc::clone(&rig.backend);
        let reg_id = responder.reg_id;
        tokio::spawn(async move { backend.deregister(&reg_id).await })
    };
    rig.until_waiting_in(&watcher, "deregister", &mut deregistering)
        .await
        .unwrap();

    let in_register = rig.waiting_in(&watcher, "register").await.unwrap();

    gate.client.batch_execute("COMMIT").await.unwrap();
    done(deregistering).await.unwrap().unwrap();
    assert_eq!(
        in_register, 0,
        "the session waits in deregister, not in register"
    );
}

#[tokio::test]
async fn a_node_that_waited_for_a_sampler_lease_in_flight_is_told_its_holder() {
    let rig = rig(Duration::from_secs(30)).await.unwrap();
    let holder = NodeId::generate();
    let rival = NodeId::generate();
    let gate = rig.gate().await.unwrap();
    let watcher = rig.watcher().await.unwrap();
    gate.client
        .batch_execute(&rig.sql("acquire_sampler", &format!("'{holder}', 15000000")))
        .await
        .unwrap();
    let mut asking = {
        let backend = Arc::clone(&rig.backend);
        tokio::spawn(async move {
            backend
                .acquire_sampler(&rival, Duration::from_secs(15))
                .await
        })
    };
    rig.until_waiting_in(&watcher, "acquire_sampler", &mut asking)
        .await
        .unwrap();

    gate.client.batch_execute("COMMIT").await.unwrap();

    assert_eq!(
        done(asking).await.unwrap().unwrap(),
        SamplerLease::HeldBy(holder)
    );
}

#[tokio::test]
async fn through_a_pooler_with_two_server_sessions_a_lock_wait_holds_one_and_another_call_goes_on()
{
    let running = support::start_with_pool_size(Variant::PgBouncer, NEWEST, 2)
        .await
        .unwrap();
    let rig = rig_on(running, Duration::from_secs(30)).await.unwrap();
    let gate = rig.gate().await.unwrap();
    let watcher = rig.watcher().await.unwrap();
    gate.client
        .batch_execute(&format!(
            "UPDATE \"{}\".contract_seq SET seq = 5",
            rig.schema
        ))
        .await
        .unwrap();
    let mut push = {
        let backend = Arc::clone(&rig.backend);
        tokio::spawn(async move { backend.put_revision(write(1).unwrap(), Seq::from(0)).await })
    };
    rig.until_waiting_in(&watcher, "put_revision", &mut push)
        .await
        .unwrap();

    let sampler = done({
        let backend = Arc::clone(&rig.backend);
        let node = NodeId::generate();
        tokio::spawn(async move {
            backend
                .acquire_sampler(&node, Duration::from_secs(15))
                .await
        })
    })
    .await
    .unwrap()
    .unwrap();
    gate.client.batch_execute("COMMIT").await.unwrap();

    assert_eq!(
        sampler,
        SamplerLease::Held,
        "the second server session served a call while the first waited for a lock"
    );
    assert_eq!(
        done(push).await.unwrap().unwrap(),
        PutRevision::SeqMismatch {
            current: Seq::from(5)
        },
        "the push that waited behind the pooler read the sequence again after the lock was released"
    );
}

#[tokio::test]
async fn a_serialization_failure_in_a_push_rolled_it_back_and_leaves_it_not_executed() {
    let rig = rig(Duration::from_secs(30)).await.unwrap();
    support::administer(
        rig.running.admin_url(),
        &format!(
            "CREATE FUNCTION \"{schema}\".refuse_to_serialize() RETURNS trigger LANGUAGE plpgsql AS $$ \
             BEGIN RAISE EXCEPTION 'could not serialize access' USING ERRCODE = '40001'; END $$; \
             CREATE TRIGGER refuse_to_serialize BEFORE UPDATE ON \"{schema}\".contract_seq \
             FOR EACH ROW EXECUTE FUNCTION \"{schema}\".refuse_to_serialize()",
            schema = rig.schema
        ),
    )
    .await
    .unwrap();

    let error = rig
        .backend
        .put_revision(write(1).unwrap(), Seq::from(0))
        .await
        .unwrap_err();

    let BackendError::NotExecuted { source } = error else {
        panic!("{error:?}");
    };
    assert_eq!(
        source
            .downcast_ref::<tokio_postgres::Error>()
            .and_then(tokio_postgres::Error::code),
        Some(&tokio_postgres::error::SqlState::T_R_SERIALIZATION_FAILURE)
    );
    assert_eq!(
        rig.count(&format!(
            "SELECT count(*) FROM \"{}\".revisions",
            rig.schema
        ))
        .await
        .unwrap(),
        0,
        "the push that failed to serialize left no revision"
    );
}

#[tokio::test]
async fn a_database_whose_default_isolation_is_repeatable_read_does_not_change_what_a_waiting_push_reads()
 {
    let running = support::start(Variant::Plain, NEWEST).await.unwrap();
    support::administer(
        running.admin_url(),
        "ALTER DATABASE postgres SET default_transaction_isolation = 'repeatable read'",
    )
    .await
    .unwrap();
    let schema = format!("contention_{}", uuid::Uuid::now_v7().simple());
    let clock = Arc::new(ManualClock::new(
        Ts::try_from(1_700_000_000_000_000).unwrap(),
    ));
    let backend = Arc::new(
        PostgresBackend::connect_with_clock(
            running
                .settings_within(&schema, Duration::from_secs(30))
                .unwrap(),
            Arc::clone(&clock),
        )
        .await
        .unwrap(),
    );
    backend.migrate(LAYOUT_VERSION).await.unwrap();
    let rig = Rig {
        running,
        schema,
        clock,
        backend,
    };
    let gate = rig.gate().await.unwrap();
    let watcher = rig.watcher().await.unwrap();
    gate.client
        .batch_execute(&format!(
            "SELECT seq FROM \"{}\".contract_seq FOR UPDATE",
            rig.schema
        ))
        .await
        .unwrap();
    let mut push = {
        let backend = Arc::clone(&rig.backend);
        tokio::spawn(async move { backend.put_revision(write(1).unwrap(), Seq::from(0)).await })
    };
    rig.until_waiting_in(&watcher, "put_revision", &mut push)
        .await
        .unwrap();
    gate.client
        .batch_execute(&format!(
            "UPDATE \"{}\".contract_seq SET seq = 1; COMMIT",
            rig.schema
        ))
        .await
        .unwrap();

    let answer = done(push).await.unwrap().unwrap();

    assert_eq!(
        answer,
        PutRevision::SeqMismatch {
            current: Seq::from(1)
        },
        "the push read the sequence again after its wait, as READ COMMITTED does, and did not fail to serialize"
    );
}

fn internal_error(error: BackendError) -> Option<PostgresBackendError> {
    let BackendError::Internal { source } = error else {
        return None;
    };
    source.downcast_ref::<PostgresBackendError>().cloned()
}

#[tokio::test]
async fn a_sequence_that_cannot_advance_fails_the_write_and_the_deletion_without_changing_anything()
{
    let rig = rig(Duration::from_secs(30)).await.unwrap();
    rig.backend
        .put_revision(write(1).unwrap(), Seq::from(0))
        .await
        .unwrap();
    rig.count(&format!(
        "WITH moved AS (UPDATE \"{}\".contract_seq SET seq = 9223372036854775807 RETURNING 1) \
         SELECT count(*) FROM moved",
        rig.schema
    ))
    .await
    .unwrap();
    let top = Seq::from(9_223_372_036_854_775_807);

    let push = rig.backend.put_revision(write(2).unwrap(), top).await;
    let deletion = rig
        .backend
        .delete_contract(&package().unwrap(), top, &BTreeSet::new())
        .await;

    assert_eq!(
        internal_error(push.unwrap_err()),
        Some(PostgresBackendError::SeqExhausted)
    );
    assert_eq!(
        internal_error(deletion.unwrap_err()),
        Some(PostgresBackendError::SeqExhausted)
    );
    assert_eq!(
        rig.backend
            .revisions(&package().unwrap())
            .await
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn a_contract_whose_revision_numbers_are_used_up_refuses_a_push_and_keeps_what_it_has() {
    let rig = rig(Duration::from_secs(30)).await.unwrap();
    rig.backend
        .put_revision(write(1).unwrap(), Seq::from(0))
        .await
        .unwrap();
    rig.count(&format!(
        "WITH moved AS (UPDATE \"{}\".contracts SET latest = 4294967295 RETURNING 1) \
         SELECT count(*) FROM moved",
        rig.schema
    ))
    .await
    .unwrap();

    let error = rig
        .backend
        .put_revision(write(2).unwrap(), Seq::from(1))
        .await
        .unwrap_err();

    assert_eq!(
        internal_error(error),
        Some(PostgresBackendError::RevisionsExhausted {
            package: package().unwrap()
        })
    );
    assert_eq!(
        rig.count(&format!("SELECT seq FROM \"{}\".contract_seq", rig.schema))
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        rig.backend
            .revisions(&package().unwrap())
            .await
            .unwrap()
            .len(),
        1
    );
}
