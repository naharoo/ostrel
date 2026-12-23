use std::collections::BTreeSet;
#[cfg(feature = "test-clock")]
use std::sync::Arc;
use std::time::Duration;

#[cfg(feature = "test-clock")]
use ostrel_backend::Clock;
use ostrel_backend::types::{
    Admission, AppendResult, AttemptProgress, AttemptResult, AttemptState, AuditEvent, AuditFilter,
    CallFilter, CallRecord, CallSelector, CallStatus, CallSummary, CancelRequest, CancelResult,
    Capabilities, Channel, ClaimId, ClaimRequest, Claimed, ClusterCounts, Completion,
    ContractChanges, ContractDeletion, DedupRecord, Deregistration, DispatchSpec, DispatchedClaim,
    Event, EventStream, Expired, ExpiryId, ExpiryKind, GroupInfo, LeaseState, LocalClaim, NewCall,
    Next, NodeInfo, Page, Paged, PutRevision, RegFilter, RegRenewal, Registration,
    RegistrationInfo, Resolve, Retention, Revision, RevisionMeta, RevisionNumber, RevisionWrite,
    SamplerLease, Seq, SessionId, StoredResult, StreamItem, StreamRef, StreamState, SweepKind,
    Transition, WrappedDek,
};
use ostrel_backend::{Backend, Result};
use ostrel_gateway_proto::identifiers::{AttemptRef, CallId, ContractPackage, OpId, RegId};
use ostrel_gateway_proto::ostrel::gateway::v1::BranchResult;
use ostrel_values::{DekId, NodeId, Ts};
use postgres_types::Type;

use crate::connection::CommandPool;
use crate::error::{ConnectError, PostgresBackendError, command_failed};
use crate::layout::{LayoutAction, check_migration_target, layout_action, parse_layout};
use crate::migrations::{ensure_schema, lock_statement, parts, read_layout, record_layout};
use crate::schema::SchemaName;
use crate::settings::PostgresSettings;
use crate::time::{NonDecreasing, TimeSource, ts_from_micros};

/// The database's clock in microseconds. `clock_timestamp()` moves while a transaction runs, and the
/// non-decreasing guard of the adapter keeps readings from going back.
const DATABASE_TIME_MICROS: &str =
    "SELECT (extract(epoch FROM clock_timestamp()) * 1000000)::bigint";

/// The largest value a `bytea` column holds with room for the rest of a row and the wire message.
const MAX_VALUE_BYTES: u64 = 512 * 1024 * 1024;

/// State survives restarts as far as the server's durability settings allow, all nodes share it, and Postgres
/// has no time to live: the sweepers do the cleanup. Notices exist only while the settings keep them on.
pub(crate) const fn capabilities(notifications: bool) -> Capabilities {
    Capabilities {
        native_expiry: false,
        notifications,
        durable: true,
        multi_node: true,
        max_value_bytes: MAX_VALUE_BYTES,
    }
}

/// The Backend that keeps all state in Postgres.
pub struct PostgresBackend {
    pool: CommandPool,
    schema: SchemaName,
    #[cfg_attr(
        not(feature = "test-clock"),
        expect(
            dead_code,
            reason = "only the injected clock of a test build is read; a product reads the database's"
        )
    )]
    time: TimeSource,
    monotonic: NonDecreasing,
    #[expect(
        dead_code,
        reason = "the methods that sweep read what the Backend keeps"
    )]
    retention: Retention,
    capabilities: Capabilities,
}

impl PostgresBackend {
    /// Connects and refuses a server older than the supported versions.
    ///
    /// # Errors
    ///
    /// When the server cannot be reached, refuses the node or is too old.
    pub async fn connect(settings: PostgresSettings) -> std::result::Result<Self, ConnectError> {
        Self::connect_with_time(settings, TimeSource::Database).await
    }

    /// Like [`PostgresBackend::connect`], but Backend time is `clock`'s, so tests control it.
    ///
    /// # Errors
    ///
    /// As [`PostgresBackend::connect`].
    #[cfg(feature = "test-clock")]
    pub async fn connect_with_clock<C: Clock + 'static>(
        settings: PostgresSettings,
        clock: Arc<C>,
    ) -> std::result::Result<Self, ConnectError> {
        Self::connect_with_time(settings, TimeSource::Injected(clock)).await
    }

    async fn connect_with_time(
        settings: PostgresSettings,
        time: TimeSource,
    ) -> std::result::Result<Self, ConnectError> {
        let pool = CommandPool::open(
            &settings.target,
            settings.pool_size,
            settings.command_timeout,
        )
        .await?;
        Ok(Self {
            pool,
            schema: settings.schema,
            time,
            monotonic: NonDecreasing::default(),
            retention: settings.retention,
            capabilities: capabilities(settings.notifications.enabled),
        })
    }

    /// Loses the record of `call_id` and nothing else, as a failover that lost its write would, for tests that
    /// need a call that is gone where other records still name it.
    ///
    /// # Errors
    ///
    /// Always: the calls are not built yet, so there is nothing to lose.
    #[cfg(feature = "test-clock")]
    pub fn lose_call(&self, _call_id: &CallId) -> impl Future<Output = Result<()>> + Send {
        std::future::ready(Err(PostgresBackendError::NotImplemented {
            method: "lose_call",
        }
        .into()))
    }

    /// Removes the facts the admission stores for `call_status` from the call, as a call admitted by a node that
    /// stored none lacks them, and nothing else; answers how many of them were there to remove.
    ///
    /// # Errors
    ///
    /// Always: the calls are not built yet, so there is nothing to remove.
    #[cfg(feature = "test-clock")]
    pub fn forget_status_facts(
        &self,
        _call_id: &CallId,
        _fields: &[&str],
    ) -> impl Future<Output = Result<u64>> + Send {
        std::future::ready(Err(PostgresBackendError::NotImplemented {
            method: "forget_status_facts",
        }
        .into()))
    }
}

#[async_trait::async_trait]
impl Backend for PostgresBackend {
    fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }

    async fn now(&self) -> Result<Ts> {
        #[cfg(feature = "test-clock")]
        if let Some(injected) = self.time.injected() {
            return Ok(self.monotonic.observe(injected));
        }
        let mut connection = self.pool.connection().await?;
        let transaction = self.pool.bounded_transaction(&mut connection).await?;
        let rows = transaction
            .query_typed(DATABASE_TIME_MICROS, &[])
            .await
            .map_err(command_failed)?;
        transaction.commit().await.map_err(command_failed)?;
        let [row] = rows.as_slice() else {
            return Err(PostgresBackendError::UnexpectedReply {
                statement: "the database time",
                expected: "one row",
            }
            .into());
        };
        Ok(self
            .monotonic
            .observe(ts_from_micros(row.get::<_, i64>(0))?))
    }

    async fn layout_version(&self) -> Result<Option<u32>> {
        let mut connection = self.pool.connection().await?;
        let transaction = self.pool.bounded_transaction(&mut connection).await?;
        let table = format!("{}.meta", self.schema.quoted());
        let present = transaction
            .query_typed(
                "SELECT to_regclass($1)::text IS NOT NULL",
                &[(&table, Type::TEXT)],
            )
            .await
            .map_err(command_failed)?;
        let present = present.first().is_some_and(|row| row.get::<_, bool>(0));
        let stored = if present {
            transaction
                .query_typed(&read_layout(&self.schema), &[])
                .await
                .map_err(command_failed)?
                .first()
                .map(|row| row.get::<_, String>(0))
        } else {
            None
        };
        transaction.commit().await.map_err(command_failed)?;
        Ok(stored.as_deref().map(parse_layout).transpose()?)
    }

    async fn migrate(&self, to: u32) -> Result<()> {
        check_migration_target(to)?;
        let mut connection = self.pool.connection().await?;
        let transaction = connection.transaction().await.map_err(command_failed)?;
        // The migration is an operator's command: it waits for the lock as long as another node's migration
        // runs, and is bounded by the statement timeout of the role, if the operator set one.
        transaction
            .batch_execute("SET LOCAL statement_timeout = 0")
            .await
            .map_err(command_failed)?;
        transaction
            .batch_execute(&lock_statement(&self.schema))
            .await
            .map_err(command_failed)?;
        transaction
            .batch_execute(&ensure_schema(&self.schema))
            .await
            .map_err(command_failed)?;
        let mut statements = parts(&self.schema);
        for part in statements.by_ref().take(1) {
            transaction
                .batch_execute(&part)
                .await
                .map_err(command_failed)?;
        }
        let stored = transaction
            .query_typed(&read_layout(&self.schema), &[])
            .await
            .map_err(command_failed)?
            .first()
            .map(|row| row.get::<_, String>(0));
        let found = stored.as_deref().map(parse_layout).transpose()?;
        let action = layout_action(found, to)?;
        for part in statements {
            transaction
                .batch_execute(&part)
                .await
                .map_err(command_failed)?;
        }
        if action == LayoutAction::Install {
            transaction
                .batch_execute(&record_layout(&self.schema, to))
                .await
                .map_err(command_failed)?;
        }
        transaction.commit().await.map_err(command_failed)?;
        Ok(())
    }

    async fn put_revision(&self, _w: RevisionWrite, _expect_seq: Seq) -> Result<PutRevision> {
        Err(PostgresBackendError::NotImplemented {
            method: "put_revision",
        }
        .into())
    }

    async fn delete_contract(
        &self,
        _package: &ContractPackage,
        _expect_seq: Seq,
        _ops: &BTreeSet<OpId>,
    ) -> Result<ContractDeletion> {
        Err(PostgresBackendError::NotImplemented {
            method: "delete_contract",
        }
        .into())
    }

    async fn contracts(&self, _since: Seq) -> Result<ContractChanges> {
        Err(PostgresBackendError::NotImplemented {
            method: "contracts",
        }
        .into())
    }

    async fn revision(
        &self,
        _package: &ContractPackage,
        _rev: RevisionNumber,
    ) -> Result<Option<Revision>> {
        Err(PostgresBackendError::NotImplemented { method: "revision" }.into())
    }

    async fn revisions(&self, _package: &ContractPackage) -> Result<Vec<RevisionMeta>> {
        Err(PostgresBackendError::NotImplemented {
            method: "revisions",
        }
        .into())
    }

    async fn node_heartbeat(&self, _node: &NodeInfo, _ttl: Duration) -> Result<()> {
        Err(PostgresBackendError::NotImplemented {
            method: "node_heartbeat",
        }
        .into())
    }

    async fn node_leave(&self, _node_id: &NodeId) -> Result<()> {
        Err(PostgresBackendError::NotImplemented {
            method: "node_leave",
        }
        .into())
    }

    async fn nodes(&self) -> Result<Vec<NodeInfo>> {
        Err(PostgresBackendError::NotImplemented { method: "nodes" }.into())
    }

    async fn acquire_sampler(&self, _node: &NodeId, _ttl: Duration) -> Result<SamplerLease> {
        Err(PostgresBackendError::NotImplemented {
            method: "acquire_sampler",
        }
        .into())
    }

    async fn release_sampler(&self, _node: &NodeId) -> Result<()> {
        Err(PostgresBackendError::NotImplemented {
            method: "release_sampler",
        }
        .into())
    }

    async fn cluster_counts(&self) -> Result<ClusterCounts> {
        Err(PostgresBackendError::NotImplemented {
            method: "cluster_counts",
        }
        .into())
    }

    async fn register(&self, _r: Registration) -> Result<RegId> {
        Err(PostgresBackendError::NotImplemented { method: "register" }.into())
    }

    async fn renew(&self, _session: &SessionId, _regs: &[RegRenewal]) -> Result<Vec<LeaseState>> {
        Err(PostgresBackendError::NotImplemented { method: "renew" }.into())
    }

    async fn deregister(&self, _reg_id: &RegId) -> Result<Deregistration> {
        Err(PostgresBackendError::NotImplemented {
            method: "deregister",
        }
        .into())
    }

    async fn members(&self, _op: &OpId, _asker: &NodeId) -> Result<Vec<GroupInfo>> {
        Err(PostgresBackendError::NotImplemented { method: "members" }.into())
    }

    async fn registrations(&self, _f: RegFilter, _page: Page) -> Result<Paged<RegistrationInfo>> {
        Err(PostgresBackendError::NotImplemented {
            method: "registrations",
        }
        .into())
    }

    async fn admit(&self, _c: NewCall) -> Result<Admission> {
        Err(PostgresBackendError::NotImplemented { method: "admit" }.into())
    }

    async fn wait(
        &self,
        _call: &CallId,
        _until: Ts,
        _recheck_at: Option<Ts>,
    ) -> Result<Transition> {
        Err(PostgresBackendError::NotImplemented { method: "wait" }.into())
    }

    async fn dispatch(&self, _call: &CallId, _d: DispatchSpec) -> Result<Transition> {
        Err(PostgresBackendError::NotImplemented { method: "dispatch" }.into())
    }

    async fn claim_invocations(&self, _c: ClaimRequest) -> Result<Claimed> {
        Err(PostgresBackendError::NotImplemented {
            method: "claim_invocations",
        }
        .into())
    }

    async fn dispatch_and_claim(
        &self,
        _call: &CallId,
        _d: DispatchSpec,
        _claim: LocalClaim,
    ) -> Result<DispatchedClaim> {
        Err(PostgresBackendError::NotImplemented {
            method: "dispatch_and_claim",
        }
        .into())
    }

    async fn complete(
        &self,
        _a: &AttemptRef,
        _r: AttemptResult,
        _next: Next,
    ) -> Result<Completion> {
        Err(PostgresBackendError::NotImplemented { method: "complete" }.into())
    }

    async fn resolve(&self, _r: Resolve) -> Result<Transition> {
        Err(PostgresBackendError::NotImplemented { method: "resolve" }.into())
    }

    async fn progress(&self, _p: &[AttemptProgress]) -> Result<Vec<AttemptState>> {
        Err(PostgresBackendError::NotImplemented { method: "progress" }.into())
    }

    async fn cancel(&self, _s: CallSelector, _c: CancelRequest) -> Result<CancelResult> {
        Err(PostgresBackendError::NotImplemented { method: "cancel" }.into())
    }

    async fn call(&self, _id: &CallId) -> Result<Option<CallRecord>> {
        Err(PostgresBackendError::NotImplemented { method: "call" }.into())
    }

    async fn call_status(&self, _id: &CallId) -> Result<Option<CallStatus>> {
        Err(PostgresBackendError::NotImplemented {
            method: "call_status",
        }
        .into())
    }

    async fn calls(&self, _f: CallFilter, _page: Page) -> Result<Paged<CallSummary>> {
        Err(PostgresBackendError::NotImplemented { method: "calls" }.into())
    }

    async fn result(&self, _id: &CallId) -> Result<Option<StoredResult>> {
        Err(PostgresBackendError::NotImplemented { method: "result" }.into())
    }

    async fn branch_results(
        &self,
        _id: &CallId,
        _excluded: &BTreeSet<String>,
    ) -> Result<Option<Vec<BranchResult>>> {
        Err(PostgresBackendError::NotImplemented {
            method: "branch_results",
        }
        .into())
    }

    async fn dedup_record(
        &self,
        _op: &OpId,
        _scope: &str,
        _key: &str,
    ) -> Result<Option<DedupRecord>> {
        Err(PostgresBackendError::NotImplemented {
            method: "dedup_record",
        }
        .into())
    }

    async fn grant(&self, _s: &StreamRef, _granted_seq: u64, _granted_bytes: u64) -> Result<()> {
        Err(PostgresBackendError::NotImplemented { method: "grant" }.into())
    }

    async fn stream_state(&self, _s: &StreamRef) -> Result<StreamState> {
        Err(PostgresBackendError::NotImplemented {
            method: "stream_state",
        }
        .into())
    }

    async fn append(&self, _s: &StreamRef, _item: StreamItem) -> Result<AppendResult> {
        Err(PostgresBackendError::NotImplemented { method: "append" }.into())
    }

    async fn read(&self, _s: &StreamRef, _from_seq: u64, _max: u32) -> Result<Vec<StreamItem>> {
        Err(PostgresBackendError::NotImplemented { method: "read" }.into())
    }

    async fn streaming_calls_of(&self, _node_id: &NodeId) -> Result<Vec<CallId>> {
        Err(PostgresBackendError::NotImplemented {
            method: "streaming_calls_of",
        }
        .into())
    }

    async fn claim_expired(
        &self,
        _claim_id: ClaimId,
        _kind: ExpiryKind,
        _batch: u32,
        _claim_ttl: Duration,
    ) -> Result<Vec<Expired>> {
        Err(PostgresBackendError::NotImplemented {
            method: "claim_expired",
        }
        .into())
    }

    async fn release_expired(&self, _kind: ExpiryKind, _claim_id: &ClaimId) -> Result<()> {
        Err(PostgresBackendError::NotImplemented {
            method: "release_expired",
        }
        .into())
    }

    async fn ack_expired(
        &self,
        _kind: ExpiryKind,
        _claim_id: &ClaimId,
        _ids: &[ExpiryId],
    ) -> Result<()> {
        Err(PostgresBackendError::NotImplemented {
            method: "ack_expired",
        }
        .into())
    }

    async fn sweep(&self, _kind: SweepKind, _batch: u32) -> Result<u64> {
        Err(PostgresBackendError::NotImplemented { method: "sweep" }.into())
    }

    async fn subscribe(&self, _channels: &[Channel]) -> Result<EventStream> {
        Err(PostgresBackendError::NotImplemented {
            method: "subscribe",
        }
        .into())
    }

    async fn unsubscribe(&self, _channels: &[Channel]) -> Result<()> {
        Err(PostgresBackendError::NotImplemented {
            method: "unsubscribe",
        }
        .into())
    }

    async fn notify(&self, _channel: Channel, _event: Event) -> Result<()> {
        Err(PostgresBackendError::NotImplemented { method: "notify" }.into())
    }

    async fn put_dek(&self, _dek: WrappedDek) -> Result<()> {
        Err(PostgresBackendError::NotImplemented { method: "put_dek" }.into())
    }

    async fn dek(&self, _id: &DekId) -> Result<Option<WrappedDek>> {
        Err(PostgresBackendError::NotImplemented { method: "dek" }.into())
    }

    async fn append_audit(&self, _e: AuditEvent) -> Result<()> {
        Err(PostgresBackendError::NotImplemented {
            method: "append_audit",
        }
        .into())
    }

    async fn audit(&self, _f: AuditFilter, _page: Page) -> Result<Paged<AuditEvent>> {
        Err(PostgresBackendError::NotImplemented { method: "audit" }.into())
    }
}

#[cfg(test)]
#[path = "backend_test.rs"]
mod backend_test;
