use std::collections::BTreeSet;
#[cfg(feature = "test-clock")]
use std::sync::Arc;
use std::time::Duration;

#[cfg(feature = "test-clock")]
use ostrel_backend::Clock;
use ostrel_backend::types::{
    Admission, AppendResult, AttemptProgress, AttemptResult, AttemptState, AuditEvent, AuditFilter,
    CallFilter, CallRecord, CallSelector, CallStatus, CallSummary, CancelRequest, CancelResult,
    Capabilities, Channel, ClaimId, ClaimRequest, Claimed, ClosureOwner, ClusterCounts, Completion,
    ContractChanges, ContractDeletion, DedupRecord, Deregistration, DispatchSpec, DispatchedClaim,
    Event, EventStream, Expired, ExpiryId, ExpiryKind, GroupInfo, LeaseState, LocalClaim, NewCall,
    Next, NodeInfo, Page, Paged, PutRevision, RegFilter, RegRenewal, Registration,
    RegistrationInfo, Resolve, Retention, Revision, RevisionMeta, RevisionNumber, RevisionWrite,
    SamplerLease, Seq, SessionId, StoredResult, StreamItem, StreamRef, StreamState, SweepKind,
    Transition, WaitAnswer, WaitEntry, WrappedDek, check_wait_batch,
};
use ostrel_backend::{Backend, Result};
use ostrel_gateway_proto::identifiers::{AttemptRef, CallId, ContractPackage, OpId, RegId};
use ostrel_gateway_proto::ostrel::gateway::v1::BranchResult;
use ostrel_values::{DekId, NodeId, Ts};

use redis::Value;

use crate::admission::Admitting;
use crate::attempt_progress::Renewing;
use crate::audit::{AuditAppending, AuditListing};
use crate::call_listing::CallListing;
use crate::call_record::stored_call;
use crate::call_status::{StatusRead, stored_status};
use crate::cancellation::Cancelling;
use crate::claim::Claiming;
use crate::completion::Completing;
use crate::connection::CommandPool;
use crate::contracts::{
    contract_changes, delete_contract_args, deletion_outcome, put_outcome, put_revision_args,
    revision_history, stored_revision,
};
use crate::counts::cluster_counts;
use crate::dedup::DedupLookup;
use crate::deks::{DekPut, dek_args, stored_dek};
use crate::dispatch::Dispatching;
use crate::dispatch_claim::DispatchClaiming;
use crate::error::{ConnectError, command_failed};
use crate::eviction::{EvictionPolicy, check_eviction_policy};
use crate::expiry::{ExpiryAck, ExpiryClaim, ExpiryRelease, acknowledged, released};
use crate::keys::Keys;
use crate::layout::{check_migration_target, migration_outcome, migration_source, parse_layout};
use crate::membership::{
    Listing, Registering, deregister_args, deregistration, group_members, leases, renew_args,
};
use crate::nodes::{Heartbeat, live_nodes, node_leave_args};
use crate::notifications::{Notifications, published};
use crate::resolution::Resolving;
use crate::sampler::{Acquiring, release_args};
use crate::scripts::{ScriptArgs, ScriptName, Scripts};
use crate::settings::RedisSettings;
#[cfg(feature = "step-log")]
use crate::settings::RedisTarget;
use crate::stored_result::{stored_branch_results, stored_result};
use crate::streams;
use crate::sweeping::Sweeping;
use crate::time::{NonDecreasing, TimeSource, ts_from_reply};
use crate::waiting::WaitingBatch;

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
    notifications: Notifications,
    keys: Keys,
    time: NonDecreasing,
    retention: Retention,
    #[cfg(feature = "step-log")]
    shard_label: String,
}

impl RedisBackend {
    /// Deletes the contract as the port does; with an `owner`, only if the ops are closed for it within its lease,
    /// checked in the step that writes.
    pub(crate) async fn delete_contract_under(
        &self,
        owner: Option<&ClosureOwner>,
        package: &ContractPackage,
        expect_seq: Seq,
        ops: &BTreeSet<OpId>,
    ) -> Result<ContractDeletion> {
        let channel = self.keys.channel(&Channel::Contracts);
        let reply = self
            .run(
                ScriptName::DeleteContract,
                &delete_contract_args(package, expect_seq, &channel, owner, ops),
            )
            .await?;
        deletion_outcome(package, reply)
    }

    /// Connects, refuses a Redis that evicts keys, and loads every script.
    ///
    /// Logs a warning when the eviction policy cannot be read, as on managed Redis that forbids `CONFIG`.
    pub async fn connect(settings: RedisSettings) -> Result<Self, ConnectError> {
        Self::connect_with_time(settings, TimeSource::for_connection()).await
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
        #[cfg(feature = "step-log")]
        let shard_label = match &settings.target {
            RedisTarget::Standalone(info) => info.addr().to_string(),
            RedisTarget::Sentinel { master_name, .. } => master_name.clone(),
        };
        let pool = CommandPool::open(
            settings.target,
            settings.pool_size,
            settings.command_timeout,
        )
        .await?;
        let keys = Keys::new(settings.key_prefix);
        let scripts = Scripts::new(time, keys.prefix());
        {
            let mut connection = pool.connection().await?;
            warn_if_unverified(check_eviction_policy(&mut connection).await?);
            scripts.load_all(&mut connection).await?;
        }
        let notifications = Notifications::open(&pool, keys.clone(), settings.pubsub_connections)
            .await
            .map_err(|source| ConnectError::Unreachable { source })?;
        Ok(Self {
            pool,
            scripts,
            notifications,
            keys,
            time: NonDecreasing::default(),
            retention: settings.retention,
            #[cfg(feature = "step-log")]
            shard_label,
        })
    }

    /// Deletes the record of `call_id` and nothing else, as a failover that lost its write would. For tests that
    /// need a call that is gone where other records still name it.
    ///
    /// # Errors
    ///
    /// When the command is not executed.
    #[cfg(feature = "test-clock")]
    pub async fn lose_call(&self, call_id: &CallId) -> Result<()> {
        let key = format!("{}call:{call_id}", self.keys.prefix());
        let mut connection = self.pool.connection().await?;
        connection
            .query::<()>(redis::cmd("DEL").arg(key))
            .await
            .map_err(command_failed)
    }

    /// Removes `fields`, which the admission stores for `call_status`, from the call, as a call admitted by a
    /// node that stored none lacks them, and nothing else; answers how many of them were there to remove. For
    /// tests of that call.
    ///
    /// # Errors
    ///
    /// When the command is not executed.
    #[cfg(feature = "test-clock")]
    pub async fn forget_status_facts(&self, call_id: &CallId, fields: &[&str]) -> Result<u64> {
        let key = format!("{}call:{call_id}", self.keys.prefix());
        let mut connection = self.pool.connection().await?;
        connection
            .query::<u64>(redis::cmd("HDEL").arg(key).arg(fields))
            .await
            .map_err(command_failed)
    }

    async fn run_script<T: redis::FromRedisValue>(
        &self,
        name: ScriptName,
        keys: &[String],
        args: &ScriptArgs,
    ) -> Result<T> {
        #[cfg(feature = "step-log")]
        let (began, asked) = (crate::step_log::now(), std::time::Instant::now());
        let mut connection = self.pool.connection().await?;
        #[cfg(feature = "step-log")]
        let (waited, ran_from) = (asked.elapsed(), std::time::Instant::now());
        let outcome = self
            .scripts
            .run(&mut connection, name, keys, args)
            .await
            .map_err(command_failed);
        #[cfg(feature = "step-log")]
        crate::step_log::record(
            &self.shard_label,
            name.as_str(),
            began,
            waited,
            ran_from.elapsed(),
            args.step_ids(),
        );
        outcome
    }

    /// Runs a script that names its keys itself and replies with a value its caller decodes.
    pub(crate) async fn run(&self, name: ScriptName, args: &ScriptArgs) -> Result<Value> {
        self.run_script(name, &[], args).await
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

#[async_trait::async_trait]
impl Backend for RedisBackend {
    fn capabilities(&self) -> &Capabilities {
        &CAPABILITIES
    }

    async fn now(&self) -> Result<Ts> {
        let reading: i64 = self
            .run_script(ScriptName::Now, &[], &ScriptArgs::new())
            .await?;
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
                &ScriptArgs::new().text(to).text(migration_source(to)),
            )
            .await?;
        let previous = previous.as_deref().map(parse_layout).transpose()?;
        migration_outcome(previous, to)
    }

    async fn put_revision(&self, w: RevisionWrite, expect_seq: Seq) -> Result<PutRevision> {
        let channel = self.keys.channel(&Channel::Contracts);
        let reply = self
            .run(
                ScriptName::PutRevision,
                &put_revision_args(&w, expect_seq, &channel),
            )
            .await?;
        put_outcome(ScriptName::PutRevision, &w.package, reply)
    }

    async fn delete_contract(
        &self,
        package: &ContractPackage,
        expect_seq: Seq,
        ops: &BTreeSet<OpId>,
    ) -> Result<ContractDeletion> {
        self.delete_contract_under(None, package, expect_seq, ops)
            .await
    }

    async fn contracts(&self, since: Seq) -> Result<ContractChanges> {
        let reply = self
            .run(ScriptName::Contracts, &ScriptArgs::new().text(since))
            .await?;
        contract_changes(reply)
    }

    async fn revision(
        &self,
        package: &ContractPackage,
        rev: RevisionNumber,
    ) -> Result<Option<Revision>> {
        let reply = self
            .run(
                ScriptName::Revision,
                &ScriptArgs::new().text(package).text(rev),
            )
            .await?;
        stored_revision(package, reply)
    }

    async fn revisions(&self, package: &ContractPackage) -> Result<Vec<RevisionMeta>> {
        let reply = self
            .run(ScriptName::Revisions, &ScriptArgs::new().text(package))
            .await?;
        revision_history(package, reply)
    }

    async fn node_heartbeat(&self, node: &NodeInfo, ttl: Duration) -> Result<()> {
        let heartbeat = Heartbeat::new(node, ttl)?;
        let reply = self
            .run(ScriptName::NodeHeartbeat, &heartbeat.args())
            .await?;
        heartbeat.outcome(reply)
    }

    async fn node_leave(&self, node_id: &NodeId) -> Result<()> {
        self.run(ScriptName::NodeLeave, &node_leave_args(*node_id))
            .await?;
        Ok(())
    }

    async fn nodes(&self) -> Result<Vec<NodeInfo>> {
        live_nodes(self.run(ScriptName::Nodes, &ScriptArgs::new()).await?)
    }

    async fn acquire_sampler(&self, node: &NodeId, ttl: Duration) -> Result<SamplerLease> {
        let acquiring = Acquiring::new(*node, ttl)?;
        let reply = self
            .run(ScriptName::AcquireSampler, &acquiring.args())
            .await?;
        acquiring.outcome(reply)
    }

    async fn release_sampler(&self, node: &NodeId) -> Result<()> {
        self.run(ScriptName::ReleaseSampler, &release_args(*node))
            .await?;
        Ok(())
    }

    async fn cluster_counts(&self) -> Result<ClusterCounts> {
        let reply = self
            .run(ScriptName::ClusterCounts, &ScriptArgs::new())
            .await?;
        cluster_counts(reply)
    }

    async fn register(&self, r: Registration) -> Result<RegId> {
        let registering = Registering::new(&r)?;
        let channel = self.keys.channel(&Channel::Membership);
        let reply = self
            .run(ScriptName::Register, &registering.args(&channel))
            .await?;
        registering.outcome(reply)?;
        Ok(r.reg_id)
    }

    async fn renew(&self, session: &SessionId, regs: &[RegRenewal]) -> Result<Vec<LeaseState>> {
        leases(
            self.run(ScriptName::Renew, &renew_args(session, regs))
                .await?,
        )
    }

    async fn deregister(&self, reg_id: &RegId) -> Result<Deregistration> {
        let channel = self.keys.channel(&Channel::Membership);
        deregistration(
            self.run(ScriptName::Deregister, &deregister_args(*reg_id, &channel))
                .await?,
        )
    }

    async fn members(&self, op: &OpId, asker: &NodeId) -> Result<Vec<GroupInfo>> {
        group_members(
            self.run(ScriptName::Members, &ScriptArgs::new().text(op).text(asker))
                .await?,
        )
    }

    async fn registrations(&self, f: RegFilter, page: Page) -> Result<Paged<RegistrationInfo>> {
        let listing = Listing::new(f, page)?;
        listing.page(self.run(ScriptName::Registrations, &listing.args()).await?)
    }

    async fn admit(&self, c: NewCall) -> Result<Admission> {
        let admitting = Admitting::new(&c)?;
        admitting.outcome(
            self.run(ScriptName::Admit, &admitting.args().traced(&c.call_id))
                .await?,
        )
    }

    async fn wait(&self, entries: &[WaitEntry]) -> Result<Vec<WaitAnswer>> {
        check_wait_batch(entries)?;
        let batch = WaitingBatch::new(entries)?;
        batch.answers(self.run(ScriptName::Wait, &batch.args()).await?)
    }

    async fn dispatch(&self, call: &CallId, d: DispatchSpec) -> Result<Transition> {
        let dispatching = Dispatching::new(*call, &d)?;
        dispatching.transition(
            self.run(ScriptName::Dispatch, &dispatching.args().traced(call))
                .await?,
        )
    }

    async fn dispatch_and_claim(
        &self,
        call: &CallId,
        d: DispatchSpec,
        claim: LocalClaim,
    ) -> Result<DispatchedClaim> {
        let step = DispatchClaiming::new(*call, &d, &claim)?;
        step.outcome(
            self.run(
                ScriptName::DispatchAndClaim,
                &step.args().traced(call).traced(&claim.claim_id),
            )
            .await?,
        )
    }

    async fn claim_invocations(&self, c: ClaimRequest) -> Result<Claimed> {
        let claiming = Claiming::new(&c)?;
        claiming.claimed(
            self.run(ScriptName::Claim, &claiming.args().traced(&c.claim_id))
                .await?,
        )
    }

    async fn complete(&self, a: &AttemptRef, r: AttemptResult, next: Next) -> Result<Completion> {
        let completing = Completing::new(a, &r, &next)?;
        completing.completion(
            self.run(ScriptName::Complete, &completing.args().traced(&a.call_id))
                .await?,
        )
    }

    async fn resolve(&self, r: Resolve) -> Result<Transition> {
        let resolving = Resolving::new(&r)?;
        resolving.transition(self.run(ScriptName::Resolve, &resolving.args()).await?)
    }

    async fn progress(&self, p: &[AttemptProgress]) -> Result<Vec<AttemptState>> {
        let renewing = Renewing::new(p)?;
        renewing.states(self.run(ScriptName::Progress, &renewing.args()).await?)
    }

    async fn cancel(&self, s: CallSelector, c: CancelRequest) -> Result<CancelResult> {
        let cancelling = Cancelling::new(&s, &c)?;
        Cancelling::result(self.run(ScriptName::Cancel, &cancelling.args()).await?)
    }

    async fn call(&self, id: &CallId) -> Result<Option<CallRecord>> {
        stored_call(
            self.run(ScriptName::Call, &ScriptArgs::new().text(id).traced(id))
                .await?,
        )
    }

    async fn call_status(&self, id: &CallId) -> Result<Option<CallStatus>> {
        let read = stored_status(
            id,
            self.run(
                ScriptName::CallStatus,
                &ScriptArgs::new().text(id).traced(id),
            )
            .await?,
        )?;
        match read {
            StatusRead::Absent => Ok(None),
            StatusRead::Status(status) => Ok(Some(*status)),
            StatusRead::ReadTheRecord => {
                Ok(self.call(id).await?.as_ref().map(CallStatus::of_record))
            }
        }
    }

    async fn calls(&self, f: CallFilter, page: Page) -> Result<Paged<CallSummary>> {
        let listing = CallListing::new(f, page)?;
        listing.page(self.run(ScriptName::Calls, &listing.args()).await?)
    }

    async fn result(&self, id: &CallId) -> Result<Option<StoredResult>> {
        stored_result(
            id,
            self.run(ScriptName::Result, &ScriptArgs::new().text(id).traced(id))
                .await?,
        )
    }

    async fn branch_results(
        &self,
        id: &CallId,
        excluded: &BTreeSet<String>,
    ) -> Result<Option<Vec<BranchResult>>> {
        stored_branch_results(
            id,
            self.run(
                ScriptName::BranchResults,
                &ScriptArgs::new().text(id).list(excluded.iter()),
            )
            .await?,
        )
    }

    async fn dedup_record(&self, op: &OpId, scope: &str, key: &str) -> Result<Option<DedupRecord>> {
        let lookup = DedupLookup::new(op, scope, key);
        DedupLookup::record(self.run(ScriptName::DedupRecord, &lookup.args()).await?)
    }

    async fn grant(&self, s: &StreamRef, granted_seq: u64, granted_bytes: u64) -> Result<()> {
        let args = streams::grant_args(s, granted_seq, granted_bytes)?;
        streams::granted(s, self.run(ScriptName::Grant, &args).await?)
    }

    async fn stream_state(&self, s: &StreamRef) -> Result<StreamState> {
        let args = streams::state_args(s);
        streams::state(s, self.run(ScriptName::StreamState, &args).await?)
    }

    async fn append(&self, s: &StreamRef, item: StreamItem) -> Result<AppendResult> {
        let args = streams::append_args(s, &item)?;
        streams::appended(s, self.run(ScriptName::Append, &args).await?)
    }

    async fn read(&self, s: &StreamRef, from_seq: u64, max: u32) -> Result<Vec<StreamItem>> {
        let args = streams::read_args(s, from_seq, max)?;
        streams::read(s, self.run(ScriptName::StreamRead, &args).await?)
    }

    async fn streaming_calls_of(&self, node_id: &NodeId) -> Result<Vec<CallId>> {
        let mut connection = self.pool.connection().await?;
        let members: Vec<String> = connection
            .query(redis::cmd("SMEMBERS").arg(self.keys.node_calls(node_id)))
            .await
            .map_err(command_failed)?;
        streams::node_calls(&members)
    }

    async fn claim_expired(
        &self,
        claim_id: ClaimId,
        kind: ExpiryKind,
        batch: u32,
        claim_ttl: Duration,
    ) -> Result<Vec<Expired>> {
        let claim = ExpiryClaim::new(kind, batch, claim_ttl, &claim_id)?;
        claim.claimed(
            self.run(ScriptName::ClaimExpired, &claim.args().traced(&claim_id))
                .await?,
        )
    }

    async fn release_expired(&self, kind: ExpiryKind, claim_id: &ClaimId) -> Result<()> {
        let release = ExpiryRelease::new(kind, claim_id);
        released(
            self.run(ScriptName::ReleaseExpired, &release.args().traced(claim_id))
                .await?,
        )
    }

    async fn ack_expired(
        &self,
        kind: ExpiryKind,
        claim_id: &ClaimId,
        ids: &[ExpiryId],
    ) -> Result<()> {
        let Some(ack) = ExpiryAck::new(kind, claim_id, ids) else {
            return Ok(());
        };
        acknowledged(
            self.run(ScriptName::AckExpired, &ack.args().traced(claim_id))
                .await?,
        )
    }

    async fn sweep(&self, kind: SweepKind, batch: u32) -> Result<u64> {
        let Some(sweeping) = Sweeping::new(kind, batch, &self.keys, &self.retention)? else {
            return Ok(0);
        };
        sweeping.swept(self.run(sweeping.script(), sweeping.args()).await?)
    }

    async fn subscribe(&self, channels: &[Channel]) -> Result<EventStream> {
        self.notifications.subscribe(channels).await
    }

    async fn unsubscribe(&self, channels: &[Channel]) -> Result<()> {
        self.notifications.unsubscribe(channels).await
    }

    async fn notify(&self, channel: Channel, event: Event) -> Result<()> {
        let published = published(&self.keys, &channel, &event)?;
        let mut connection = self.pool.connection().await?;
        connection
            .query::<()>(
                redis::cmd("PUBLISH")
                    .arg(published.channel)
                    .arg(published.payload),
            )
            .await
            .map_err(command_failed)
    }

    async fn put_dek(&self, dek: WrappedDek) -> Result<()> {
        let put = DekPut::new(&dek)?;
        put.outcome(self.run(ScriptName::PutDek, put.args()).await?)
    }

    async fn dek(&self, id: &DekId) -> Result<Option<WrappedDek>> {
        stored_dek(self.run(ScriptName::Dek, &dek_args(id)).await?)
    }

    async fn append_audit(&self, e: AuditEvent) -> Result<()> {
        let appending = AuditAppending::new(&e, self.retention.audit)?;
        appending.outcome(self.run(ScriptName::AppendAudit, appending.args()).await?)
    }

    async fn audit(&self, f: AuditFilter, page: Page) -> Result<Paged<AuditEvent>> {
        let listing = AuditListing::new(&f, &page, self.retention.audit)?;
        listing.page(self.run(ScriptName::Audit, listing.args()).await?)
    }
}

#[cfg(test)]
#[path = "backend_test.rs"]
mod backend_test;
