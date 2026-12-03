#[cfg(feature = "test-clock")]
use std::sync::Arc;
use std::time::Duration;

#[cfg(feature = "test-clock")]
use ostrel_backend::Clock;
use ostrel_backend::types::{
    Admission, AppendResult, AttemptProgress, AttemptResult, AttemptState, AuditEvent, AuditFilter,
    CallFilter, CallRecord, CallSelector, CallSummary, CancelRequest, CancelResult, Capabilities,
    Channel, ClaimRequest, Completion, ContractChanges, DedupRecord, DispatchSpec, Event,
    EventStream, Expired, ExpiryId, ExpiryKind, GroupInfo, Invocation, LeaseState, NewCall, Next,
    NodeInfo, Page, Paged, PutRevision, RegFilter, RegRenewal, Registration, RegistrationInfo,
    Resolve, Revision, RevisionMeta, RevisionNumber, RevisionWrite, Seq, SessionId, StoredResult,
    StreamItem, StreamRef, StreamState, SweepKind, Transition, WrappedDek,
};
use ostrel_backend::{Backend, Result};
use ostrel_proto::identifiers::{
    AttemptRef, CallId, ContractPackage, DekId, NodeId, OpId, RegId, Ts,
};

use crate::connection::CommandPool;
use crate::error::{ConnectError, RedisBackendError, command_failed};
use crate::eviction::{EvictionPolicy, check_eviction_policy};
use crate::keys::Keys;
use crate::layout::{check_migration_target, migration_outcome, parse_layout};
use crate::scripts::{ScriptName, Scripts};
use crate::settings::RedisSettings;
use crate::time::{NonDecreasing, TimeSource, ts_from_reply};

/// State survives restarts as far as the operator's persistence allows, all nodes share it, and Redis
/// expires keys itself. The largest value is Redis's 512 MiB string limit.
const CAPABILITIES: Capabilities = Capabilities {
    native_expiry: true,
    notifications: true,
    durable: true,
    multi_node: true,
    max_value_bytes: 512 * 1024 * 1024,
};

/// The Backend that keeps all state in Redis.
pub struct RedisBackend {
    pool: CommandPool,
    scripts: Scripts,
    keys: Keys,
    time: NonDecreasing,
}

impl RedisBackend {
    /// Connects, refuses a Redis that evicts keys, and loads every script.
    ///
    /// Logs a warning when the eviction policy cannot be read, as on managed Redis that forbids `CONFIG`.
    pub async fn connect(settings: RedisSettings) -> Result<Self, ConnectError> {
        Self::connect_with_time(settings, TimeSource::Redis).await
    }

    /// Like [`RedisBackend::connect`], but every script reads `clock` instead of Redis `TIME`, so tests
    /// control Backend time.
    #[cfg(feature = "test-clock")]
    pub async fn connect_with_clock<C: Clock + 'static>(
        settings: RedisSettings,
        clock: Arc<C>,
    ) -> Result<Self, ConnectError> {
        Self::connect_with_time(settings, TimeSource::Injected(clock)).await
    }

    async fn connect_with_time(
        settings: RedisSettings,
        time: TimeSource,
    ) -> Result<Self, ConnectError> {
        let pool = CommandPool::open(
            settings.target,
            settings.pool_size,
            settings.command_timeout,
        )
        .await?;
        let scripts = Scripts::new(time);
        {
            let mut connection = pool.connection().await?;
            warn_if_unverified(check_eviction_policy(&mut connection).await?);
            scripts.load_all(&mut connection).await?;
        }
        Ok(Self {
            pool,
            scripts,
            keys: Keys::new(settings.key_prefix),
            time: NonDecreasing::default(),
        })
    }

    async fn run_script<T: redis::FromRedisValue>(
        &self,
        name: ScriptName,
        keys: &[String],
        args: &[String],
    ) -> Result<T> {
        let mut connection = self.pool.connection().await?;
        self.scripts
            .run(&mut connection, name, keys, args)
            .await
            .map_err(command_failed)
    }
}

fn warn_if_unverified(policy: EvictionPolicy) {
    match policy {
        EvictionPolicy::NoEviction => {}
        EvictionPolicy::Unverified { reason } => tracing::warn!(
            error = %reason,
            "cannot verify that Redis maxmemory-policy is noeviction; make sure it is, as eviction silently loses Backend state"
        ),
    }
}

fn not_implemented<T>(method: &'static str) -> Result<T> {
    Err(RedisBackendError::NotImplemented { method }.into())
}

#[async_trait::async_trait]
impl Backend for RedisBackend {
    fn capabilities(&self) -> &Capabilities {
        &CAPABILITIES
    }

    async fn now(&self) -> Result<Ts> {
        let reading: i64 = self.run_script(ScriptName::Now, &[], &[]).await?;
        Ok(self.time.observe(ts_from_reply(reading)?))
    }

    async fn layout_version(&self) -> Result<Option<u32>> {
        let mut connection = self.pool.connection().await?;
        let stored: Option<String> = connection
            .query(redis::cmd("GET").arg(self.keys.layout()))
            .await
            .map_err(command_failed)?;
        Ok(stored.as_deref().map(parse_layout).transpose()?)
    }

    async fn migrate(&self, to: u32) -> Result<()> {
        check_migration_target(to)?;
        let previous: Option<String> = self
            .run_script(
                ScriptName::Migrate,
                &[self.keys.layout()],
                &[to.to_string()],
            )
            .await?;
        let previous = previous.as_deref().map(parse_layout).transpose()?;
        migration_outcome(previous, to)
    }

    async fn put_revision(&self, _w: RevisionWrite, _expect_seq: Seq) -> Result<PutRevision> {
        not_implemented("put_revision")
    }

    async fn delete_contract(
        &self,
        _package: &ContractPackage,
        _expect_seq: Seq,
    ) -> Result<PutRevision> {
        not_implemented("delete_contract")
    }

    async fn contracts(&self, _since: Seq) -> Result<ContractChanges> {
        not_implemented("contracts")
    }

    async fn revision(
        &self,
        _package: &ContractPackage,
        _rev: RevisionNumber,
    ) -> Result<Option<Revision>> {
        not_implemented("revision")
    }

    async fn revisions(&self, _package: &ContractPackage) -> Result<Vec<RevisionMeta>> {
        not_implemented("revisions")
    }

    async fn node_heartbeat(&self, _node: &NodeInfo, _ttl: Duration) -> Result<()> {
        not_implemented("node_heartbeat")
    }

    async fn node_leave(&self, _node_id: &NodeId) -> Result<()> {
        not_implemented("node_leave")
    }

    async fn nodes(&self) -> Result<Vec<NodeInfo>> {
        not_implemented("nodes")
    }

    async fn register(&self, _r: Registration) -> Result<RegId> {
        not_implemented("register")
    }

    async fn renew(&self, _session: &SessionId, _regs: &[RegRenewal]) -> Result<Vec<LeaseState>> {
        not_implemented("renew")
    }

    async fn deregister(&self, _reg_id: &RegId) -> Result<()> {
        not_implemented("deregister")
    }

    async fn members(&self, _op: &OpId) -> Result<Vec<GroupInfo>> {
        not_implemented("members")
    }

    async fn registrations(&self, _f: RegFilter, _page: Page) -> Result<Paged<RegistrationInfo>> {
        not_implemented("registrations")
    }

    async fn admit(&self, _c: NewCall) -> Result<Admission> {
        not_implemented("admit")
    }

    async fn wait(
        &self,
        _call: &CallId,
        _until: Ts,
        _recheck_at: Option<Ts>,
    ) -> Result<Transition> {
        not_implemented("wait")
    }

    async fn dispatch(&self, _call: &CallId, _d: DispatchSpec) -> Result<Transition> {
        not_implemented("dispatch")
    }

    async fn claim_invocations(&self, _c: ClaimRequest) -> Result<Vec<Invocation>> {
        not_implemented("claim_invocations")
    }

    async fn complete(
        &self,
        _a: &AttemptRef,
        _r: AttemptResult,
        _next: Next,
    ) -> Result<Completion> {
        not_implemented("complete")
    }

    async fn resolve(&self, _r: Resolve) -> Result<Transition> {
        not_implemented("resolve")
    }

    async fn progress(&self, _p: &[AttemptProgress]) -> Result<Vec<AttemptState>> {
        not_implemented("progress")
    }

    async fn cancel(&self, _s: CallSelector, _c: CancelRequest) -> Result<CancelResult> {
        not_implemented("cancel")
    }

    async fn call(&self, _id: &CallId) -> Result<Option<CallRecord>> {
        not_implemented("call")
    }

    async fn calls(&self, _f: CallFilter, _page: Page) -> Result<Paged<CallSummary>> {
        not_implemented("calls")
    }

    async fn result(&self, _id: &CallId) -> Result<Option<StoredResult>> {
        not_implemented("result")
    }

    async fn dedup_record(
        &self,
        _op: &OpId,
        _scope: &str,
        _key: &str,
    ) -> Result<Option<DedupRecord>> {
        not_implemented("dedup_record")
    }

    async fn grant(&self, _s: &StreamRef, _granted_seq: u64, _granted_bytes: u64) -> Result<()> {
        not_implemented("grant")
    }

    async fn stream_state(&self, _s: &StreamRef) -> Result<StreamState> {
        not_implemented("stream_state")
    }

    async fn append(&self, _s: &StreamRef, _item: StreamItem) -> Result<AppendResult> {
        not_implemented("append")
    }

    async fn read(&self, _s: &StreamRef, _from_seq: u64, _max: u32) -> Result<Vec<StreamItem>> {
        not_implemented("read")
    }

    async fn claim_expired(
        &self,
        _kind: ExpiryKind,
        _batch: u32,
        _claim_ttl: Duration,
    ) -> Result<Vec<Expired>> {
        not_implemented("claim_expired")
    }

    async fn ack_expired(&self, _kind: ExpiryKind, _ids: &[ExpiryId]) -> Result<()> {
        not_implemented("ack_expired")
    }

    async fn sweep(&self, _kind: SweepKind, _batch: u32) -> Result<u64> {
        not_implemented("sweep")
    }

    async fn subscribe(&self, _channels: &[Channel]) -> Result<EventStream> {
        not_implemented("subscribe")
    }

    async fn unsubscribe(&self, _channels: &[Channel]) -> Result<()> {
        not_implemented("unsubscribe")
    }

    async fn notify(&self, _channel: Channel, _event: Event) -> Result<()> {
        not_implemented("notify")
    }

    async fn put_dek(&self, _dek: WrappedDek) -> Result<()> {
        not_implemented("put_dek")
    }

    async fn dek(&self, _id: &DekId) -> Result<Option<WrappedDek>> {
        not_implemented("dek")
    }

    async fn append_audit(&self, _e: AuditEvent) -> Result<()> {
        not_implemented("append_audit")
    }

    async fn audit(&self, _f: AuditFilter, _page: Page) -> Result<Paged<AuditEvent>> {
        not_implemented("audit")
    }
}

#[cfg(test)]
#[path = "backend_test.rs"]
mod backend_test;
