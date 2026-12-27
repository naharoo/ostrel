use std::collections::BTreeSet;
use std::num::NonZeroUsize;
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
    Transition, WaitAnswer, WaitEntry, WrappedDek, check_wait_batch,
};
use ostrel_backend::{Backend, BackendError, Result};
use ostrel_gateway_proto::identifiers::{AttemptRef, CallId, ContractPackage, OpId, RegId};
use ostrel_gateway_proto::ostrel::gateway::v1::BranchResult;
use ostrel_values::{DekId, NodeId, Ts};
use postgres_types::Type;

use crate::call_record::record_of;
use crate::coalesce::Coalescer;
use crate::connection::CommandPool;
use crate::error::{
    ConnectError, PostgresBackendError, command_failed, unanswered_after_send,
    unanswered_before_any_write,
};
use crate::expiring::positive_batch;
use crate::functions::read_each;
use crate::layout::{LayoutAction, check_migration_target, layout_action, parse_layout};
use crate::listening::{ListenSettings, Listeners};
use crate::migrations::{ensure_schema, lock_statement, parts, read_layout, record_layout};
use crate::notices::{notice_prefix, record};
use crate::results::result_of;
use crate::schema::SchemaName;
use crate::settings::PostgresSettings;
use crate::time::{NonDecreasing, TimeSource, ts_from_micros};

/// The database's clock in microseconds. `clock_timestamp()` moves while a transaction runs, and the
/// non-decreasing guard of the adapter keeps readings from going back.
const DATABASE_TIME_MICROS: &str =
    "SELECT (extract(epoch FROM clock_timestamp()) * 1000000)::bigint";

const NOTIFICATIONS_OFF: &str =
    "backend.postgres.notifications.enabled is false, so the Backend holds no subscription";

/// The largest value a `bytea` column holds with room for the rest of a row and the wire message.
/// How many reads share one transaction of the coalesced reads; the rest wait for the next.
const READ_BATCH: NonZeroUsize = match NonZeroUsize::new(32) {
    Some(size) => size,
    None => NonZeroUsize::MIN,
};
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
    pub(crate) pool: CommandPool,
    pub(crate) schema: SchemaName,
    pub(crate) time: TimeSource,
    monotonic: NonDecreasing,
    pub(crate) retention: Retention,
    capabilities: Capabilities,
    /// The listen connections; none when notifications are off.
    listeners: Option<Listeners>,
    statuses: Coalescer<CallId, Option<CallStatus>>,
    results: Coalescer<CallId, Option<StoredResult>>,
}

impl PostgresBackend {
    /// Connects and refuses a server older than the supported versions.
    ///
    /// # Errors
    ///
    /// When the server cannot be reached, refuses the node or is too old.
    pub async fn connect(settings: PostgresSettings) -> std::result::Result<Self, ConnectError> {
        Self::connect_with_time(settings, TimeSource::for_connection()).await
    }

    /// Connects as a node that only migrates: no listen connection is opened and no self-test runs, whatever the
    /// settings say about notifications, since nothing is served that a notice could reach.
    ///
    /// # Errors
    ///
    /// As [`PostgresBackend::connect`], bar the errors of the listen connections.
    pub async fn connect_for_migration(
        settings: PostgresSettings,
    ) -> std::result::Result<Self, ConnectError> {
        Self::connect(settings.without_notifications()).await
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
        let listeners = if settings.notifications.enabled {
            let target = settings
                .notifications
                .listen
                .unwrap_or_else(|| settings.target.clone());
            Some(
                Listeners::start(
                    ListenSettings {
                        target,
                        prefix: notice_prefix(&settings.schema),
                        connections: settings.notifications.connections,
                        timeout: settings.command_timeout,
                    },
                    pool.clone(),
                )
                .await?,
            )
        } else {
            None
        };
        let statuses = Coalescer::new(READ_BATCH, {
            let (pool, schema, time) = (pool.clone(), settings.schema.clone(), time.clone());
            move |ids: Vec<CallId>| {
                let (pool, schema, time) = (pool.clone(), schema.clone(), time.clone());
                async move {
                    let keys: Vec<String> = ids.iter().map(ToString::to_string).collect();
                    let rows = read_each(&pool, &schema, &time, "call_record", &keys).await?;
                    Ok(ids
                        .iter()
                        .zip(&rows)
                        .map(|(id, rows)| {
                            Ok(record_of(rows, id)?.as_ref().map(CallStatus::of_record))
                        })
                        .collect())
                }
            }
        });
        let results = Coalescer::new(READ_BATCH, {
            let (pool, schema, time) = (pool.clone(), settings.schema.clone(), time.clone());
            move |ids: Vec<CallId>| {
                let (pool, schema, time) = (pool.clone(), schema.clone(), time.clone());
                async move {
                    let keys: Vec<String> = ids.iter().map(ToString::to_string).collect();
                    let rows = read_each(&pool, &schema, &time, "call_result", &keys).await?;
                    Ok(ids
                        .iter()
                        .zip(&rows)
                        .map(|(id, rows)| result_of(rows, id))
                        .collect())
                }
            }
        });
        Ok(Self {
            pool,
            listeners,
            statuses,
            results,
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
    /// When the function is not executed.
    #[cfg(feature = "test-clock")]
    pub fn lose_call(&self, call_id: &CallId) -> impl Future<Output = Result<()>> + Send {
        let call_id = call_id.to_string();
        async move {
            self.mutate("lose_call", &[(&call_id, Type::TEXT)])
                .await
                .map(drop)
        }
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
        let rows = self
            .pool
            .transact(unanswered_before_any_write, async |transaction| {
                let rows = transaction
                    .query_typed(DATABASE_TIME_MICROS, &[])
                    .await
                    .map_err(command_failed)?;
                transaction.commit().await.map_err(command_failed)?;
                Ok(rows)
            })
            .await?;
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
        let table = format!("{}.meta", self.schema.quoted());
        let stored = self
            .pool
            .transact(unanswered_before_any_write, async |transaction| {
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
                Ok(stored)
            })
            .await?;
        Ok(stored.as_deref().map(parse_layout).transpose()?)
    }

    async fn migrate(&self, to: u32) -> Result<()> {
        check_migration_target(to)?;
        self.pool
            .stepwise(unanswered_after_send, async |connection| {
                let pool = &self.pool;
                let transaction = pool.step(pool.bounded_transaction(connection)).await?;
                pool.step(async {
                    transaction
                        .batch_execute(&lock_statement(&self.schema))
                        .await
                        .map_err(command_failed)
                })
                .await?;
                pool.step(async {
                    transaction
                        .batch_execute(&ensure_schema(&self.schema))
                        .await
                        .map_err(command_failed)
                })
                .await?;
                let mut statements = parts(&self.schema, &self.time);
                for part in statements.by_ref().take(1) {
                    pool.step_through_batch(&part, async {
                        transaction
                            .batch_execute(&part)
                            .await
                            .map_err(command_failed)
                    })
                    .await?;
                }
                let stored = pool
                    .step(async {
                        transaction
                            .query_typed(&read_layout(&self.schema), &[])
                            .await
                            .map_err(command_failed)
                    })
                    .await?
                    .first()
                    .map(|row| row.get::<_, String>(0));
                let found = stored
                    .as_deref()
                    .map(parse_layout)
                    .transpose()
                    .map_err(BackendError::from)?;
                let action = layout_action(found, to)?;
                for part in statements {
                    pool.step_through_batch(&part, async {
                        transaction
                            .batch_execute(&part)
                            .await
                            .map_err(command_failed)
                    })
                    .await?;
                }
                if action != LayoutAction::Keep {
                    pool.step(async {
                        transaction
                            .batch_execute(&record_layout(&self.schema, to))
                            .await
                            .map_err(command_failed)
                    })
                    .await?;
                }
                pool.step(async { transaction.commit().await.map_err(command_failed) })
                    .await
            })
            .await
    }

    async fn put_revision(&self, w: RevisionWrite, expect_seq: Seq) -> Result<PutRevision> {
        self.store_revision(w, expect_seq).await
    }

    async fn delete_contract(
        &self,
        package: &ContractPackage,
        expect_seq: Seq,
        ops: &BTreeSet<OpId>,
    ) -> Result<ContractDeletion> {
        self.remove_contract(package, expect_seq, ops).await
    }

    async fn contracts(&self, since: Seq) -> Result<ContractChanges> {
        self.changes_since(since).await
    }

    async fn revision(
        &self,
        package: &ContractPackage,
        rev: RevisionNumber,
    ) -> Result<Option<Revision>> {
        self.stored_revision(package, rev).await
    }

    async fn revisions(&self, package: &ContractPackage) -> Result<Vec<RevisionMeta>> {
        self.revision_history(package).await
    }

    async fn node_heartbeat(&self, node: &NodeInfo, ttl: Duration) -> Result<()> {
        self.record_heartbeat(node, ttl).await
    }

    async fn node_leave(&self, node_id: &NodeId) -> Result<()> {
        self.remove_node(node_id).await
    }

    async fn nodes(&self) -> Result<Vec<NodeInfo>> {
        self.live_nodes().await
    }

    async fn acquire_sampler(&self, node: &NodeId, ttl: Duration) -> Result<SamplerLease> {
        self.take_sampler(node, ttl).await
    }

    async fn release_sampler(&self, node: &NodeId) -> Result<()> {
        self.give_up_sampler(node).await
    }

    async fn cluster_counts(&self) -> Result<ClusterCounts> {
        self.counts_of_cluster().await
    }

    async fn register(&self, r: Registration) -> Result<RegId> {
        self.store_registration(r).await
    }

    async fn renew(&self, session: &SessionId, regs: &[RegRenewal]) -> Result<Vec<LeaseState>> {
        self.renew_leases(session, regs).await
    }

    async fn deregister(&self, reg_id: &RegId) -> Result<Deregistration> {
        self.remove_registration(reg_id).await
    }

    async fn members(&self, op: &OpId, asker: &NodeId) -> Result<Vec<GroupInfo>> {
        self.groups_of(op, asker).await
    }

    async fn registrations(&self, f: RegFilter, page: Page) -> Result<Paged<RegistrationInfo>> {
        self.list_registrations(f, page).await
    }

    async fn admit(&self, c: NewCall) -> Result<Admission> {
        self.admit_call(&c).await
    }

    async fn wait(&self, entries: &[WaitEntry]) -> Result<Vec<WaitAnswer>> {
        check_wait_batch(entries)?;
        self.wait_for_responders(entries).await
    }

    async fn dispatch(&self, call: &CallId, d: DispatchSpec) -> Result<Transition> {
        self.dispatch_to_queues(call, &d).await
    }

    async fn claim_invocations(&self, c: ClaimRequest) -> Result<Claimed> {
        self.claim_queued(&c).await
    }

    async fn dispatch_and_claim(
        &self,
        call: &CallId,
        d: DispatchSpec,
        claim: LocalClaim,
    ) -> Result<DispatchedClaim> {
        self.dispatch_then_claim(call, &d, &claim).await
    }

    async fn complete(&self, a: &AttemptRef, r: AttemptResult, next: Next) -> Result<Completion> {
        self.complete_attempt(a, &r, &next).await
    }

    async fn resolve(&self, r: Resolve) -> Result<Transition> {
        self.resolve_call(&r).await
    }

    async fn progress(&self, p: &[AttemptProgress]) -> Result<Vec<AttemptState>> {
        self.renew_attempts(p).await
    }

    async fn cancel(&self, s: CallSelector, c: CancelRequest) -> Result<CancelResult> {
        self.cancel_call(&s, &c).await
    }

    async fn call(&self, id: &CallId) -> Result<Option<CallRecord>> {
        self.stored_call(id).await
    }

    async fn call_status(&self, id: &CallId) -> Result<Option<CallStatus>> {
        self.statuses.get(*id).await
    }

    async fn calls(&self, f: CallFilter, page: Page) -> Result<Paged<CallSummary>> {
        self.list_calls(f, page).await
    }

    async fn result(&self, id: &CallId) -> Result<Option<StoredResult>> {
        self.results.get(*id).await
    }

    async fn branch_results(
        &self,
        id: &CallId,
        excluded: &BTreeSet<String>,
    ) -> Result<Option<Vec<BranchResult>>> {
        self.stored_branch_results(id, excluded).await
    }

    async fn dedup_record(&self, op: &OpId, scope: &str, key: &str) -> Result<Option<DedupRecord>> {
        self.stored_dedup_record(op, scope, key).await
    }

    async fn grant(&self, s: &StreamRef, granted_seq: u64, granted_bytes: u64) -> Result<()> {
        self.grant_stream(s, granted_seq, granted_bytes).await
    }

    async fn stream_state(&self, s: &StreamRef) -> Result<StreamState> {
        self.state_of_stream(s).await
    }

    async fn append(&self, s: &StreamRef, item: StreamItem) -> Result<AppendResult> {
        self.append_to_stream(s, &item).await
    }

    async fn read(&self, s: &StreamRef, from_seq: u64, max: u32) -> Result<Vec<StreamItem>> {
        self.read_from_stream(s, from_seq, max).await
    }

    async fn streaming_calls_of(&self, node_id: &NodeId) -> Result<Vec<CallId>> {
        self.calls_streaming_on(node_id).await
    }

    async fn claim_expired(
        &self,
        claim_id: ClaimId,
        kind: ExpiryKind,
        batch: u32,
        claim_ttl: Duration,
    ) -> Result<Vec<Expired>> {
        self.claim_due_entries(&claim_id, kind, batch, claim_ttl)
            .await
    }

    async fn release_expired(&self, kind: ExpiryKind, claim_id: &ClaimId) -> Result<()> {
        self.release_claim(kind, claim_id).await
    }

    async fn ack_expired(
        &self,
        kind: ExpiryKind,
        claim_id: &ClaimId,
        ids: &[ExpiryId],
    ) -> Result<()> {
        self.acknowledge_entries(kind, claim_id, ids).await
    }

    async fn sweep(&self, kind: SweepKind, batch: u32) -> Result<u64> {
        positive_batch(batch, "a sweep")?;
        match kind {
            SweepKind::Revisions => self.sweep_revisions(batch).await,
            SweepKind::Registrations => self.sweep_registrations(batch).await,
            SweepKind::Nodes => self.sweep_nodes(batch).await,
            SweepKind::Calls => self.sweep_calls(batch).await,
            SweepKind::Results => self.sweep_results(batch).await,
            SweepKind::Dedup => self.sweep_dedup(batch).await,
            SweepKind::Quotas => self.sweep_quotas(batch).await,
            SweepKind::Streams => self.sweep_streams(batch).await,
            SweepKind::Deks => self.sweep_deks(batch).await,
            SweepKind::Audit => self.sweep_audit(batch).await,
        }
    }

    async fn subscribe(&self, channels: &[Channel]) -> Result<EventStream> {
        match &self.listeners {
            Some(listeners) => listeners.subscribe(channels).await,
            None => Err(BackendError::Invalid {
                detail: NOTIFICATIONS_OFF.to_owned(),
            }),
        }
    }

    async fn unsubscribe(&self, channels: &[Channel]) -> Result<()> {
        match &self.listeners {
            Some(listeners) => listeners.hub().unsubscribe(channels),
            None if channels.is_empty() => Err(BackendError::Invalid {
                detail: "an unsubscribe needs at least one channel".to_owned(),
            }),
            None => Ok(()),
        }
    }

    async fn notify(&self, channel: Channel, event: Event) -> Result<()> {
        let (name, record) = record(&channel, &event)?;
        self.mutate(
            "publish_event",
            &[(&name, Type::TEXT), (&record, Type::TEXT)],
        )
        .await
        .map(drop)
    }

    async fn put_dek(&self, dek: WrappedDek) -> Result<()> {
        self.keep_dek(dek).await
    }

    async fn dek(&self, id: &DekId) -> Result<Option<WrappedDek>> {
        self.stored_dek(id).await
    }

    async fn append_audit(&self, e: AuditEvent) -> Result<()> {
        self.keep_audit_event(e).await
    }

    async fn audit(&self, f: AuditFilter, page: Page) -> Result<Paged<AuditEvent>> {
        self.audit_events(f, page).await
    }
}

#[cfg(test)]
#[path = "backend_test.rs"]
mod backend_test;
