use std::fmt::{self, Write as _};

use redis::{ErrorKind, FromRedisValue, RedisResult, ServerErrorKind};

use crate::connection::PooledConnection;
use crate::error::ConnectError;
use crate::keys::KeyPrefix;
use crate::script_assembly::SharedLibrary;
use crate::time::TimeSource;
use crate::ttl::MAX_EXACT_INTEGER;

/// The Lua scripts that perform the adapter's atomic state transitions and the reads that must see one
/// consistent state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScriptName {
    Now,
    Migrate,
    PutRevision,
    DeleteContract,
    Contracts,
    Revision,
    Revisions,
    NodeHeartbeat,
    NodeLeave,
    Nodes,
    AcquireSampler,
    ReleaseSampler,
    ClusterCounts,
    Register,
    Renew,
    Deregister,
    Members,
    Registrations,
    Admit,
    Dispatch,
    DispatchAndClaim,
    Claim,
    Call,
    CallStatus,
    Complete,
    Resolve,
    Progress,
    Cancel,
    ClaimExpired,
    Result,
    BranchResults,
    AckExpired,
    ReleaseExpired,
    SweepCalls,
    SweepResults,
    SweepRegistrations,
    SweepNodes,
    Calls,
    SweepDedup,
    SweepQuotas,
    DedupRecord,
    Wait,
    Grant,
    StreamState,
    Append,
    StreamRead,
    SweepStreams,
    AppendAudit,
    Audit,
    SweepAudit,
    SweepRevisions,
    PutDek,
    Dek,
    ReserveQuota,
    ConfirmQuota,
    ReleaseQuota,
    FreePlace,
    SlotHolds,
    FenceAdmission,
    CloseOps,
    OpsClosedFor,
    ReopenOps,
    ReclaimOps,
    LookForLiveCall,
    ClearLapsedOpClosures,
    TakeCredit,
    GiveCredit,
    SpendCredits,
    SettleCredits,
    FreeCredits,
    LockGroup,
    UnlockGroup,
    GroupRunning,
    OpenClaimAnchor,
    SettleClaimAnchor,
}

impl ScriptName {
    /// Every script, in declaration order.
    pub(crate) const ALL: [Self; 75] = [
        Self::Now,
        Self::Migrate,
        Self::PutRevision,
        Self::DeleteContract,
        Self::Contracts,
        Self::Revision,
        Self::Revisions,
        Self::NodeHeartbeat,
        Self::NodeLeave,
        Self::Nodes,
        Self::AcquireSampler,
        Self::ReleaseSampler,
        Self::ClusterCounts,
        Self::Register,
        Self::Renew,
        Self::Deregister,
        Self::Members,
        Self::Registrations,
        Self::Admit,
        Self::Dispatch,
        Self::DispatchAndClaim,
        Self::Claim,
        Self::Call,
        Self::CallStatus,
        Self::Complete,
        Self::Resolve,
        Self::Progress,
        Self::Cancel,
        Self::ClaimExpired,
        Self::Result,
        Self::BranchResults,
        Self::AckExpired,
        Self::ReleaseExpired,
        Self::SweepCalls,
        Self::SweepResults,
        Self::SweepRegistrations,
        Self::SweepNodes,
        Self::Calls,
        Self::SweepDedup,
        Self::SweepQuotas,
        Self::DedupRecord,
        Self::Wait,
        Self::Grant,
        Self::StreamState,
        Self::Append,
        Self::StreamRead,
        Self::SweepStreams,
        Self::AppendAudit,
        Self::Audit,
        Self::SweepAudit,
        Self::SweepRevisions,
        Self::PutDek,
        Self::Dek,
        Self::ReserveQuota,
        Self::ConfirmQuota,
        Self::ReleaseQuota,
        Self::FreePlace,
        Self::SlotHolds,
        Self::FenceAdmission,
        Self::CloseOps,
        Self::OpsClosedFor,
        Self::ReopenOps,
        Self::ReclaimOps,
        Self::LookForLiveCall,
        Self::ClearLapsedOpClosures,
        Self::TakeCredit,
        Self::GiveCredit,
        Self::SpendCredits,
        Self::SettleCredits,
        Self::FreeCredits,
        Self::LockGroup,
        Self::UnlockGroup,
        Self::GroupRunning,
        Self::OpenClaimAnchor,
        Self::SettleClaimAnchor,
    ];

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Now => "now",
            Self::Migrate => "migrate",
            Self::PutRevision => "put_revision",
            Self::DeleteContract => "delete_contract",
            Self::Contracts => "contracts",
            Self::Revision => "revision",
            Self::Revisions => "revisions",
            Self::NodeHeartbeat => "node_heartbeat",
            Self::NodeLeave => "node_leave",
            Self::Nodes => "nodes",
            Self::AcquireSampler => "acquire_sampler",
            Self::ReleaseSampler => "release_sampler",
            Self::ClusterCounts => "cluster_counts",
            Self::Register => "register",
            Self::Renew => "renew",
            Self::Deregister => "deregister",
            Self::Members => "members",
            Self::Registrations => "registrations",
            Self::Admit => "admit",
            Self::Dispatch => "dispatch",
            Self::DispatchAndClaim => "dispatch_and_claim",
            Self::Claim => "claim",
            Self::Call => "call",
            Self::CallStatus => "call_status",
            Self::Complete => "complete",
            Self::Resolve => "resolve",
            Self::Progress => "progress",
            Self::Cancel => "cancel",
            Self::ClaimExpired => "claim_expired",
            Self::Result => "result",
            Self::BranchResults => "branch_results",
            Self::AckExpired => "ack_expired",
            Self::ReleaseExpired => "release_expired",
            Self::SweepCalls => "sweep_calls",
            Self::SweepResults => "sweep_results",
            Self::SweepRegistrations => "sweep_registrations",
            Self::SweepNodes => "sweep_nodes",
            Self::AppendAudit => "append_audit",
            Self::Audit => "audit",
            Self::SweepAudit => "sweep_audit",
            Self::SweepRevisions => "sweep_revisions",
            Self::PutDek => "put_dek",
            Self::Dek => "dek",
            Self::ReserveQuota => "reserve_quota",
            Self::ConfirmQuota => "confirm_quota",
            Self::ReleaseQuota => "release_quota",
            Self::FreePlace => "free_place",
            Self::SlotHolds => "slot_holds",
            Self::FenceAdmission => "fence_admission",
            Self::CloseOps => "close_ops",
            Self::OpsClosedFor => "ops_closed_for",
            Self::ReopenOps => "reopen_ops",
            Self::ReclaimOps => "reclaim_ops",
            Self::LookForLiveCall => "look_for_live_call",
            Self::ClearLapsedOpClosures => "clear_lapsed_op_closures",
            Self::TakeCredit => "take_credit",
            Self::GiveCredit => "give_credit",
            Self::SpendCredits => "spend_credits",
            Self::SettleCredits => "settle_credits",
            Self::FreeCredits => "free_credits",
            Self::LockGroup => "lock_group",
            Self::UnlockGroup => "unlock_group",
            Self::GroupRunning => "group_running",
            Self::OpenClaimAnchor => "open_claim_anchor",
            Self::SettleClaimAnchor => "settle_claim_anchor",
            Self::Calls => "calls",
            Self::SweepDedup => "sweep_dedup",
            Self::SweepQuotas => "sweep_quotas",
            Self::DedupRecord => "dedup_record",
            Self::Wait => "wait",
            Self::Grant => "grant",
            Self::StreamState => "stream_state",
            Self::Append => "append",
            Self::StreamRead => "stream_read",
            Self::SweepStreams => "sweep_streams",
        }
    }

    pub(crate) fn body(self) -> &'static str {
        match self {
            Self::Now => include_str!("scripts/now.lua"),
            Self::Migrate => include_str!("scripts/migrate.lua"),
            Self::PutRevision => include_str!("scripts/put_revision.lua"),
            Self::DeleteContract => include_str!("scripts/delete_contract.lua"),
            Self::Contracts => include_str!("scripts/contracts.lua"),
            Self::Revision => include_str!("scripts/revision.lua"),
            Self::Revisions => include_str!("scripts/revisions.lua"),
            Self::NodeHeartbeat => include_str!("scripts/node_heartbeat.lua"),
            Self::NodeLeave => include_str!("scripts/node_leave.lua"),
            Self::Nodes => include_str!("scripts/nodes.lua"),
            Self::AcquireSampler => include_str!("scripts/acquire_sampler.lua"),
            Self::ReleaseSampler => include_str!("scripts/release_sampler.lua"),
            Self::ClusterCounts => include_str!("scripts/cluster_counts.lua"),
            Self::Register => include_str!("scripts/register.lua"),
            Self::Renew => include_str!("scripts/renew.lua"),
            Self::Deregister => include_str!("scripts/deregister.lua"),
            Self::Members => include_str!("scripts/members.lua"),
            Self::Registrations => include_str!("scripts/registrations.lua"),
            Self::Admit => include_str!("scripts/admit.lua"),
            Self::Dispatch => include_str!("scripts/dispatch.lua"),
            Self::DispatchAndClaim => concat!(
                include_str!("scripts/dispatch_and_claim_head.lua"),
                "\n",
                include_str!("scripts/claim_machinery.lua"),
                "\n",
                include_str!("scripts/dispatch_and_claim.lua"),
            ),
            Self::Claim => concat!(
                include_str!("scripts/claim_head.lua"),
                "\n",
                include_str!("scripts/claim_machinery.lua"),
                "\n",
                include_str!("scripts/claim.lua"),
            ),
            Self::Call => include_str!("scripts/call.lua"),
            Self::CallStatus => include_str!("scripts/call_status.lua"),
            Self::Complete => include_str!("scripts/complete.lua"),
            Self::Resolve => include_str!("scripts/resolve.lua"),
            Self::Progress => include_str!("scripts/progress.lua"),
            Self::Cancel => include_str!("scripts/cancel.lua"),
            Self::ClaimExpired => include_str!("scripts/claim_expired.lua"),
            Self::Result => include_str!("scripts/result.lua"),
            Self::BranchResults => include_str!("scripts/branch_results.lua"),
            Self::AckExpired => include_str!("scripts/ack_expired.lua"),
            Self::ReleaseExpired => include_str!("scripts/release_expired.lua"),
            Self::SweepCalls => include_str!("scripts/sweep_calls.lua"),
            Self::SweepResults => include_str!("scripts/sweep_results.lua"),
            Self::SweepRegistrations => include_str!("scripts/sweep_registrations.lua"),
            Self::SweepNodes => include_str!("scripts/sweep_nodes.lua"),
            Self::AppendAudit => include_str!("scripts/audit_append.lua"),
            Self::Audit => include_str!("scripts/audit.lua"),
            Self::SweepAudit => include_str!("scripts/sweep_audit.lua"),
            Self::SweepRevisions => include_str!("scripts/sweep_revisions.lua"),
            Self::PutDek => include_str!("scripts/put_dek.lua"),
            Self::Dek => include_str!("scripts/dek.lua"),
            Self::ReserveQuota => include_str!("scripts/reserve_quota.lua"),
            Self::ConfirmQuota => include_str!("scripts/confirm_quota.lua"),
            Self::ReleaseQuota => include_str!("scripts/release_quota.lua"),
            Self::FreePlace => include_str!("scripts/free_place.lua"),
            Self::SlotHolds => include_str!("scripts/slot_holds.lua"),
            Self::FenceAdmission => include_str!("scripts/fence_admission.lua"),
            Self::CloseOps => include_str!("scripts/close_ops.lua"),
            Self::OpsClosedFor => include_str!("scripts/ops_closed_for.lua"),
            Self::ReopenOps => include_str!("scripts/reopen_ops.lua"),
            Self::ReclaimOps => include_str!("scripts/reclaim_ops.lua"),
            Self::LookForLiveCall => include_str!("scripts/look_for_live_call.lua"),
            Self::ClearLapsedOpClosures => include_str!("scripts/clear_lapsed_op_closures.lua"),
            Self::TakeCredit => include_str!("scripts/take_credit.lua"),
            Self::GiveCredit => include_str!("scripts/give_credit.lua"),
            Self::SpendCredits => include_str!("scripts/spend_credits.lua"),
            Self::SettleCredits => include_str!("scripts/settle_credits.lua"),
            Self::FreeCredits => include_str!("scripts/free_credits.lua"),
            Self::LockGroup => include_str!("scripts/lock_group.lua"),
            Self::UnlockGroup => include_str!("scripts/unlock_group.lua"),
            Self::GroupRunning => include_str!("scripts/group_running.lua"),
            Self::OpenClaimAnchor => include_str!("scripts/open_claim_anchor.lua"),
            Self::SettleClaimAnchor => include_str!("scripts/settle_claim_anchor.lua"),
            Self::Calls => include_str!("scripts/calls.lua"),
            Self::SweepDedup => include_str!("scripts/sweep_dedup.lua"),
            Self::SweepQuotas => include_str!("scripts/sweep_quotas.lua"),
            Self::DedupRecord => include_str!("scripts/dedup_record.lua"),
            Self::Wait => include_str!("scripts/wait.lua"),
            Self::Grant => include_str!("scripts/grant.lua"),
            Self::StreamState => include_str!("scripts/stream_state.lua"),
            Self::Append => include_str!("scripts/append.lua"),
            Self::StreamRead => include_str!("scripts/stream_read.lua"),
            Self::SweepStreams => include_str!("scripts/sweep_streams.lua"),
        }
    }

    fn index(self) -> usize {
        self as usize
    }
}

/// The definitions every script starts with after its time prelude: the key prefix and the numeric limits
/// scripts enforce, each taken from its one home in the adapter.
fn constants_prelude(prefix: &KeyPrefix) -> String {
    format!(
        "local P = {}\nlocal MAX_EXACT_INTEGER = {MAX_EXACT_INTEGER}\nlocal MAX_REVISION = {}\n",
        lua_string_literal(&prefix.to_string()),
        u32::MAX
    )
}

/// `text` as a Lua string literal of decimal byte escapes, which holds any bytes, quotes and newlines
/// included.
pub(crate) fn lua_string_literal(text: &str) -> String {
    let mut literal = String::from("\"");
    for byte in text.bytes() {
        // Writing to a String cannot fail.
        let _infallible = write!(literal, "\\{byte}");
    }
    literal.push('"');
    literal
}

pub(crate) struct Script {
    pub(crate) source: String,
    /// What Redis knows the script by once loaded.
    pub(crate) sha: String,
}

impl Script {
    #[expect(
        clippy::expect_used,
        reason = "the scripts are embedded at build time, and a test assembles every one"
    )]
    fn new(
        name: ScriptName,
        time: &TimeSource,
        prefix: &KeyPrefix,
        shared: &SharedLibrary,
    ) -> Self {
        let body = name.body();
        let shared_part = shared
            .assemble(name.as_str(), body)
            .expect("every embedded script uses only fields its table has");
        let source = format!(
            "{}\n{}\n{}\n{}",
            time.prelude(prefix),
            constants_prelude(prefix),
            shared_part,
            body
        );
        let sha = redis::Script::new(&source).get_hash().to_owned();
        Self { source, sha }
    }
}

/// The arguments of one script invocation, each sent as a binary-safe string.
#[derive(Clone, Default)]
pub(crate) struct ScriptArgs(
    Vec<Vec<u8>>,
    /// The call and claim ids the step is for, which the step log of a benchmark node names it by; never sent.
    #[cfg(feature = "step-log")]
    Vec<String>,
);

/// Equal when they send the same arguments: the ids a step is traced with are not part of what it asks.
impl PartialEq for ScriptArgs {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl Eq for ScriptArgs {}

impl ScriptArgs {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub(crate) fn text(mut self, value: impl fmt::Display) -> Self {
        self.0.push(value.to_string().into_bytes());
        self
    }

    #[must_use]
    pub(crate) fn bytes(mut self, value: &[u8]) -> Self {
        self.0.push(value.to_vec());
        self
    }

    /// Names the call or claim the step is for in the step log of a benchmark node.
    #[must_use]
    #[cfg(feature = "step-log")]
    pub(crate) fn traced(mut self, id: &impl fmt::Display) -> Self {
        self.1.push(id.to_string());
        self
    }

    /// In a build without the step log nothing is kept, and the id is not even formatted.
    #[must_use]
    #[cfg(not(feature = "step-log"))]
    pub(crate) fn traced(self, _id: &impl fmt::Display) -> Self {
        self
    }

    #[cfg(feature = "step-log")]
    pub(crate) fn step_ids(&self) -> &[String] {
        &self.1
    }

    /// A count followed by the items, so a script can read a list of any length and the arguments after it.
    #[must_use]
    pub(crate) fn list<T: fmt::Display>(self, items: impl ExactSizeIterator<Item = T>) -> Self {
        let counted = self.text(items.len());
        items.fold(counted, Self::text)
    }
}

impl fmt::Debug for ScriptArgs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list()
            .entries(self.0.iter().map(|arg| String::from_utf8_lossy(arg)))
            .finish()
    }
}

/// Every script, built for one time source and key prefix, and how to run them.
pub(crate) struct Scripts {
    time: TimeSource,
    scripts: Box<[Script]>,
}

impl Scripts {
    #[expect(
        clippy::expect_used,
        reason = "the library and the scripts are embedded at build time, and a test assembles every one"
    )]
    pub(crate) fn new(time: TimeSource, prefix: &KeyPrefix) -> Self {
        let shared = SharedLibrary::parse(include_str!("scripts/shared.lua"))
            .expect("the embedded shared library has only declarations at its top level");
        Self {
            scripts: ScriptName::ALL
                .into_iter()
                .map(|name| Script::new(name, &time, prefix, &shared))
                .collect(),
            time,
        }
    }

    #[expect(
        clippy::indexing_slicing,
        reason = "scripts are built from ScriptName::ALL, which lists every name in declaration order"
    )]
    pub(crate) fn script(&self, name: ScriptName) -> &Script {
        &self.scripts[name.index()]
    }

    /// Loads every script, so the first invocations need no reload.
    pub(crate) async fn load_all(
        &self,
        connection: &mut PooledConnection<'_>,
    ) -> Result<(), ConnectError> {
        for name in ScriptName::ALL {
            load(connection, self.script(name))
                .await
                .map_err(|source| ConnectError::ScriptLoad {
                    script: name.as_str(),
                    source,
                })?;
        }
        Ok(())
    }

    /// Runs the script by its SHA1, loading it again first if Redis has forgotten it (after a restart, a
    /// failover or `SCRIPT FLUSH`).
    pub(crate) async fn run<T: FromRedisValue>(
        &self,
        connection: &mut PooledConnection<'_>,
        name: ScriptName,
        keys: &[String],
        args: &ScriptArgs,
    ) -> RedisResult<T> {
        let script = self.script(name);
        let mut command = redis::cmd("EVALSHA");
        command
            .arg(&script.sha)
            .arg(keys.len())
            .arg(keys)
            .arg(&args.0);
        if let Some(time) = self.time.script_time_arg() {
            command.arg(time);
        }
        match connection.query(&command).await {
            Err(error) if error.kind() == ErrorKind::Server(ServerErrorKind::NoScript) => {
                load(connection, script).await?;
                connection.query(&command).await
            }
            result => result,
        }
    }
}

async fn load(connection: &mut PooledConnection<'_>, script: &Script) -> RedisResult<()> {
    connection
        .query(redis::cmd("SCRIPT").arg("LOAD").arg(&script.source))
        .await
}

#[cfg(test)]
#[path = "scripts_test.rs"]
mod scripts_test;
