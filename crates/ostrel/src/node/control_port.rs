//! The control port of a node: the Admin API's contract endpoints.

use std::sync::Arc;
use std::time::SystemTime;

use axum::Router;
use ostrel_auth::client::{ClientAuth, ClientSummary};
use ostrel_auth::control::ControlAuth;
use ostrel_backend::types::{Made, Moved};
use ostrel_backend::{Backend, ShardUnanswered};
use ostrel_config::{AuthConfig, CanonicalConfig, ListenerConfig};
use ostrel_control::ClientSource;
use ostrel_control::admin_api::{
    AdminApiState, AdminReads, AdminWrites, BulkCancelled, BulkProgress, CancelAnswer,
    ContractCheck, ContractDeletion, ContractPush, LoginDiscovery, PayloadAsked, Read, ReadError,
    ReadFuture, RemovedRegistration, Write, WriteError, WriteFuture, WriteTasks, router,
};
use ostrel_core::audit::{
    AuditFilter, AuditListError, AuditLog, AuditRecord, BackendError, Page, Paged,
};
use ostrel_core::auth_failures::AuthFailures;
use ostrel_core::call_listing::{CallFilter, CallRecord, CallSummary, CallsShown, DedupRecord};
use ostrel_core::cancellation::{CancelReason, CancelResult};
use ostrel_core::contract_diff::{DiffError, RevisionDiff, diff_revisions};
use ostrel_core::contract_listing::{
    ContractView, RevisionMeta, RevisionNumber, find_contract, find_revision, list_contracts,
    list_revisions,
};
use ostrel_core::inspection::{Inspected, Inspection, InspectionRefused};
use ostrel_core::key_paging::page_by_key;
use ostrel_core::live_counts::{LiveCounts, live_counts};
use ostrel_core::membership_listing::{NodesAt, RegFilter, RegistrationInfo};
use ostrel_core::op_listing::{OpView, find_op, list_ops};
use ostrel_core::operator_cancel::OperatorCancels;
use ostrel_core::payload_seal::PayloadSeal;
use ostrel_core::registration_removal::RegistrationRemovals;
use ostrel_core::stream_view::{StreamView, stream_view};
use ostrel_core::trace_context::read_trace;
use ostrel_gateway_proto::identifiers::{CallId, ContractPackage, OpId, RegId};
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_registry::latest_revisions::LatestRevisions;
use ostrel_registry::pipeline::{ContractPipeline, DeleteError, delete_contract};
use ostrel_values::NodeId;

use crate::node::shard_view::ShardReport;
use ostrel_core::membership_listing::ShardInfo;

/// The parts of a node the Admin API's contract endpoints read, which live as long as the process.
#[derive(Clone, Copy)]
pub struct ContractParts {
    pub pipeline: &'static ContractPipeline,
    pub backend: &'static dyn Backend,
    pub latest: &'static LatestRevisions,
}

/// The contract check and push of this node, each reading the Backend through the node's pipeline.
pub fn contract_endpoints(parts: ContractParts) -> (ContractCheck, ContractPush) {
    let ContractParts {
        pipeline,
        backend,
        latest,
    } = parts;
    (
        ContractCheck::new(move |principal, request| {
            Box::pin(async move { pipeline.check(backend, latest, &principal, &request).await })
        }),
        ContractPush::new(move |principal, request| {
            Box::pin(async move { pipeline.push(backend, latest, &principal, &request).await })
        }),
    )
}

/// What a read of one record the Backend failed is reported as: a request it refuses as the caller's mistake, a
/// Backend that did not answer as unavailable, and anything else as a failure whose cause is logged here and
/// not told.
fn read_failure(error: &BackendError, what: &str) -> ReadError {
    match error {
        BackendError::Invalid { .. } => {
            ReadError::Invalid(format!("the Backend refused to read {what}"))
        }
        BackendError::NotExecuted { .. } | BackendError::Ambiguous { .. } => {
            ReadError::Unavailable(did_not_answer(error))
        }
        BackendError::Conflict { .. } | BackendError::Internal { .. } => {
            tracing::error!(read = what, error = %with_sources(error), "an Admin API read failed");
            ReadError::Internal(format!("{what} could not be read"))
        }
    }
}

/// What did not answer: the shard a sharded Backend traced the failure to, or else the Backend.
fn did_not_answer(error: &BackendError) -> String {
    ShardUnanswered::of(error).map_or_else(
        || "the Backend did not answer".to_owned(),
        |shard| format!("shard {shard} did not answer"),
    )
}

/// The text of an error and of every error under it, which is where a Backend failure keeps its cause.
fn with_sources(error: &(dyn std::error::Error + 'static)) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

/// What a listing the Backend failed is reported as: as a read of one record, except that a request the Backend
/// refuses is a cursor it did not issue.
fn listing_failure(error: &BackendError, what: &str) -> ReadError {
    match error {
        BackendError::Invalid { .. } => {
            ReadError::Invalid("the cursor was not issued by this listing".to_owned())
        }
        BackendError::NotExecuted { .. }
        | BackendError::Ambiguous { .. }
        | BackendError::Conflict { .. }
        | BackendError::Internal { .. } => read_failure(error, what),
    }
}

/// The audit read of this node: what its audit log stored, as the control plane asks for it.
fn audit_read(
    log: Arc<AuditLog>,
) -> impl Fn((AuditFilter, Page)) -> ReadFuture<Paged<AuditRecord>> + Send + Sync + 'static {
    move |(filter, page)| {
        let log = Arc::clone(&log);
        Box::pin(async move {
            log.list(filter, page).await.map_err(|error| match error {
                AuditListError::NotStored => ReadError::Unavailable(
                    "audit records are not stored in the Backend; set `audit.store_in_backend`"
                        .to_owned(),
                ),
                AuditListError::Backend(error) => listing_failure(&error, "the audit log"),
            })
        })
    }
}

/// The calls read of this node: the call summaries its Backend lists.
fn calls_read(
    backend: &'static dyn Backend,
) -> impl Fn((CallFilter, Page)) -> ReadFuture<Paged<CallSummary>> + Send + Sync + 'static {
    move |(filter, page)| {
        Box::pin(async move {
            backend
                .calls(filter, page)
                .await
                .map_err(|error| listing_failure(&error, "the calls"))
        })
    }
}

/// The calls read of this node for a display: the call summaries its Backend lists, and the shards that did not
/// answer.
fn calls_shown_read(
    backend: &'static dyn Backend,
) -> impl Fn((CallFilter, Page)) -> ReadFuture<CallsShown> + Send + Sync + 'static {
    move |(filter, page)| {
        Box::pin(async move {
            backend
                .calls_shown(filter, page)
                .await
                .map_err(|error| listing_failure(&error, "the calls"))
        })
    }
}

/// The call read of this node: the record its Backend holds of one call.
fn call_read(
    backend: &'static dyn Backend,
) -> impl Fn(CallId) -> ReadFuture<Option<CallRecord>> + Send + Sync + 'static {
    move |call_id| {
        Box::pin(async move {
            backend
                .call(&call_id)
                .await
                .map_err(|error| read_failure(&error, "the call"))
        })
    }
}

/// The counts read of this node: what its Backend holds of the cluster now.
fn counts_read(
    backend: &'static dyn Backend,
) -> impl Fn(()) -> ReadFuture<LiveCounts> + Send + Sync + 'static {
    move |()| {
        Box::pin(async move {
            live_counts(backend)
                .await
                .map_err(|error| read_failure(&error, "the counts"))
        })
    }
}

/// The stream read of this node: what the channels of a streaming call hold, over its Backend.
fn streams_read(
    backend: &'static dyn Backend,
) -> impl Fn((CallId, ExchangePattern)) -> ReadFuture<Option<StreamView>> + Send + Sync + 'static {
    move |(call_id, pattern)| {
        Box::pin(async move {
            stream_view(backend, call_id, pattern)
                .await
                .map_err(|error| read_failure(&error, "the channels of the call"))
        })
    }
}

/// The payload read of this node: an admin's inspection of one payload of a call, over its Backend, its latest
/// revisions and its seal. A refusal is an answer; only a failure of the read itself is not.
fn payload_read(
    backend: &'static dyn Backend,
    latest: &'static LatestRevisions,
    seal: Arc<PayloadSeal>,
) -> impl Fn(PayloadAsked) -> ReadFuture<Result<Inspected, InspectionRefused>> + Send + Sync + 'static
{
    move |(call_id, part, branch, clearance)| {
        let seal = Arc::clone(&seal);
        Box::pin(async move {
            let inspection = Inspection::new(backend, latest, &seal);
            Ok(match branch {
                Some(group) => inspection.inspect_branch(call_id, &group, clearance).await,
                None => inspection.inspect(call_id, part, clearance).await,
            })
        })
    }
}

/// The config read of this node: the canonical rendering of the config it started on.
fn config_read(
    canonical: Arc<CanonicalConfig>,
) -> impl Fn(()) -> ReadFuture<CanonicalConfig> + Send + Sync + 'static {
    move |()| {
        let canonical = Arc::clone(&canonical);
        Box::pin(async move { Ok(CanonicalConfig::clone(&canonical)) })
    }
}

/// The ops read of this node: the ops of its latest revisions, with the groups serving each.
fn ops_read(
    backend: &'static dyn Backend,
    latest: &'static LatestRevisions,
    node_id: NodeId,
) -> impl Fn(Page) -> ReadFuture<Paged<OpView>> + Send + Sync + 'static {
    move |page| {
        Box::pin(async move {
            list_ops(latest, backend, &node_id, &page)
                .await
                .map_err(|error| listing_failure(&error, "the ops"))
        })
    }
}

/// The op read of this node: one op of its latest revisions.
fn op_read(
    backend: &'static dyn Backend,
    latest: &'static LatestRevisions,
    node_id: NodeId,
) -> impl Fn(OpId) -> ReadFuture<Option<OpView>> + Send + Sync + 'static {
    move |id| {
        Box::pin(async move {
            find_op(latest, backend, &node_id, &id)
                .await
                .map_err(|error| read_failure(&error, "the op"))
        })
    }
}

/// The registrations read of this node: the live registrations its Backend lists.
fn registrations_read(
    backend: &'static dyn Backend,
) -> impl Fn((RegFilter, Page)) -> ReadFuture<Paged<RegistrationInfo>> + Send + Sync + 'static {
    move |(filter, page)| {
        Box::pin(async move {
            backend
                .registrations(filter, page)
                .await
                .map_err(|error| listing_failure(&error, "the registrations"))
        })
    }
}

/// The nodes read of this node: the nodes its Backend lists, paged by node id.
fn nodes_read(
    backend: &'static dyn Backend,
) -> impl Fn(Page) -> ReadFuture<NodesAt> + Send + Sync + 'static {
    move |page| {
        Box::pin(async move {
            let nodes = backend
                .nodes()
                .await
                .map_err(|error| listing_failure(&error, "the nodes"))?;
            let at = backend
                .now()
                .await
                .map_err(|error| listing_failure(&error, "the Backend time"))?;
            Ok(NodesAt {
                at,
                nodes: page_by_key(nodes, |node| node.node_id.to_string(), &page),
            })
        })
    }
}

/// The shards read of this node: the shards of its Backend as it last probed them, none for a Backend that is one.
fn shards_read(
    shards: Option<Arc<dyn ShardReport>>,
) -> impl Fn(()) -> ReadFuture<Vec<ShardInfo>> + Send + Sync + 'static {
    move |()| {
        let listed = shards
            .as_ref()
            .map_or_else(Vec::new, |shards| shards.listing());
        Box::pin(async move { Ok(listed) })
    }
}

/// The listeners read of this node: the Listeners of the config it started on, paged by name.
fn listeners_read(
    listeners: Arc<[ListenerConfig]>,
) -> impl Fn(Page) -> ReadFuture<Paged<ListenerConfig>> + Send + Sync + 'static {
    move |page| {
        let listeners = Arc::clone(&listeners);
        Box::pin(async move {
            Ok(page_by_key(
                listeners.to_vec(),
                |listener| listener.name.clone(),
                &page,
            ))
        })
    }
}

/// The clients read of this node: the Clients of its client registry, paged by id, as summaries. A node with no
/// client auth lists none.
fn clients_read(
    auth: Option<Arc<ClientAuth>>,
) -> impl Fn(Page) -> ReadFuture<Paged<ClientSummary>> + Send + Sync + 'static {
    move |page| {
        let summaries = auth
            .as_ref()
            .map_or_else(Vec::new, |auth| auth.client_summaries());
        Box::pin(async move { Ok(page_by_key(summaries, |client| client.id.clone(), &page)) })
    }
}

/// The dedup read of this node: the Dedup Record its Backend holds for an op, scope and key.
fn dedup_read(
    backend: &'static dyn Backend,
) -> impl Fn((OpId, String, String)) -> ReadFuture<Option<DedupRecord>> + Send + Sync + 'static {
    move |(op, scope, key)| {
        Box::pin(async move {
            backend
                .dedup_record(&op, &scope, &key)
                .await
                .map_err(|error| read_failure(&error, "the dedup record"))
        })
    }
}

/// The contracts read of this node: the latest revision of every contract it holds, paged by package.
fn contracts_read(
    latest: &'static LatestRevisions,
) -> impl Fn(Page) -> ReadFuture<Paged<ContractView>> + Send + Sync + 'static {
    move |page| {
        Box::pin(async move {
            Ok(page_by_key(
                list_contracts(latest),
                |view| view.package.to_string(),
                &page,
            ))
        })
    }
}

/// The contract read of this node: the latest revision of one contract it holds.
fn contract_read(
    latest: &'static LatestRevisions,
) -> impl Fn(ContractPackage) -> ReadFuture<Option<ContractView>> + Send + Sync + 'static {
    move |package| Box::pin(async move { Ok(find_contract(latest, &package)) })
}

/// The revisions read of this node: the revisions its Backend holds of a contract, paged by revision number.
/// The cursor is the number padded to ten digits, so that the order of the keys is the order of the numbers.
fn revisions_read(
    backend: &'static dyn Backend,
) -> impl Fn((ContractPackage, Page)) -> ReadFuture<Option<Paged<RevisionMeta>>> + Send + Sync + 'static
{
    move |(package, page)| {
        Box::pin(async move {
            list_revisions(backend, &package)
                .await
                .map(|history| {
                    history.map(|metas| {
                        page_by_key(metas, |meta| format!("{:010}", meta.revision.get()), &page)
                    })
                })
                .map_err(|error| listing_failure(&error, "the revisions"))
        })
    }
}

/// The revision read of this node: one revision of a contract, as its Backend stores it.
fn revision_read(
    backend: &'static dyn Backend,
    latest: &'static LatestRevisions,
) -> impl Fn((ContractPackage, RevisionNumber)) -> ReadFuture<Option<ContractView>> + Send + Sync + 'static
{
    move |(package, number)| {
        Box::pin(async move {
            find_revision(latest, backend, &package, number)
                .await
                .map_err(|error| read_failure(&error, "the revision"))
        })
    }
}

/// The diff read of this node: what differs between two revisions of a contract, the newer named first.
fn diff_read(
    backend: &'static dyn Backend,
    latest: &'static LatestRevisions,
) -> impl Fn((ContractPackage, RevisionNumber, RevisionNumber)) -> ReadFuture<Option<RevisionDiff>>
+ Send
+ Sync
+ 'static {
    move |(package, new, old)| {
        Box::pin(async move {
            diff_revisions(latest, backend, &package, new, old)
                .await
                .map_err(|error| diff_failure(&error))
        })
    }
}

/// What a diff that failed is reported as: the Backend's failures as every read reports them, and a revision
/// whose ops do not read under this node's config as a conflict that names the revision, without the text of
/// what did not read.
fn diff_failure(error: &DiffError) -> ReadError {
    match error {
        DiffError::Backend(error) => read_failure(error, "the revisions"),
        DiffError::Unreadable { revision, cause } => {
            tracing::error!(read = "the revisions", %revision, error = %cause, "an Admin API read failed");
            ReadError::Conflict(format!(
                "revision {revision} does not read under this node's config, so it cannot be compared"
            ))
        }
    }
}

/// What a write the Backend failed is reported as: a Backend that did not answer, and did not execute the write,
/// as unavailable; one that may have executed it, or whose own failure may follow an applied write, as unconfirmed;
/// and a conflict or an invalid write as a failure whose cause stays in the node.
fn write_failure(error: &BackendError, what: &str) -> WriteError {
    match error {
        BackendError::NotExecuted { .. } => {
            WriteError::Unavailable("the Backend did not answer".to_owned())
        }
        BackendError::Ambiguous { .. } | BackendError::Internal { .. } => {
            WriteError::Unconfirmed(format!(
                "the Backend did not confirm {what}: it may have been applied, so check before repeating it"
            ))
        }
        BackendError::Invalid { .. } | BackendError::Conflict { .. } => {
            WriteError::Internal(format!("{what} could not be made"))
        }
    }
}

/// What the node answers for a deletion that did not delete: the answers the caller is told as outcomes, and for a
/// failure of the Backend the write failure every write reports. A deletion of more ops than the Backend takes is
/// the caller's to know; any other refusal of the Backend as invalid is a fault of the node, which the caller is
/// not told the cause of.
fn deletion_error(error: DeleteError) -> Result<ContractDeletion, WriteError> {
    match error {
        DeleteError::NotFound => Ok(ContractDeletion::NotFound),
        DeleteError::InUse { ops } => Ok(ContractDeletion::InUse(
            ops.iter().map(ToString::to_string).collect(),
        )),
        DeleteError::Conflict { .. } => Ok(ContractDeletion::Conflict),
        DeleteError::TooManyOps { .. } => Err(WriteError::Invalid(error.to_string())),
        DeleteError::UnreadableRevision { .. } => Err(WriteError::Internal(
            "the deletion could not be made: a revision of the contract cannot be read".to_owned(),
        )),
        DeleteError::Backend(error) => Err(write_failure(&error, "the deletion")),
    }
}

/// The cancel write of this node: the operator's cancel of one call through its Backend.
fn cancel_write(
    backend: &'static dyn Backend,
) -> impl Fn((CallId, String, CancelReason)) -> WriteFuture<Option<CancelAnswer>> + Send + Sync + 'static
{
    move |(call_id, by, reason)| {
        Box::pin(async move {
            let cancels = OperatorCancels::new(backend);
            match cancels.cancel(call_id, &by, &reason).await {
                Ok(CancelResult::Stopping { call_id, moved }) => {
                    let (trace_id, span_id) = trace_of_made(backend, call_id, &moved).await;
                    Ok(Some(CancelAnswer {
                        call_id,
                        outcome: None,
                        made: moved.made == Made::New,
                        trace_id,
                        span_id,
                    }))
                }
                Ok(CancelResult::Finished {
                    call_id,
                    outcome,
                    moved,
                }) => {
                    let (trace_id, span_id) = trace_of_made(backend, call_id, &moved).await;
                    Ok(Some(CancelAnswer {
                        call_id,
                        outcome: Some(outcome),
                        made: moved.made == Made::New,
                        trace_id,
                        span_id,
                    }))
                }
                Ok(CancelResult::NotFound) => Ok(None),
                Err(error) => Err(write_failure(&error, "the cancel")),
            }
        })
    }
}

/// The trace of a call the operator's cancel changed, which its audit record carries; a repeat that changed nothing
/// is recorded with none and reads nothing.
async fn trace_of_made(backend: &dyn Backend, call_id: CallId, moved: &Moved) -> (String, String) {
    if moved.made == Made::New {
        read_trace(backend, &call_id).await
    } else {
        (String::new(), String::new())
    }
}

/// The bulk cancel write of this node: the operator's cancel of the calls a filter matches. A Backend failure is
/// part of the answer, beside how many calls were cancelled before it.
fn cancel_matching_write(
    backend: &'static dyn Backend,
) -> impl Fn((CallFilter, String, CancelReason, BulkProgress)) -> WriteFuture<BulkCancelled>
+ Send
+ Sync
+ 'static {
    move |(filter, by, reason, progress)| {
        Box::pin(async move {
            let done = OperatorCancels::new(backend)
                .cancel_matching(filter, &by, &reason, progress.counter())
                .await;
            Ok(BulkCancelled {
                cancelled: done.cancelled,
                more: done.more,
                failure: done
                    .failure
                    .map(|error| write_failure(&error, "the bulk cancel")),
            })
        })
    }
}

/// The removal write of this node: the forced removal of one registration through its Backend.
fn remove_registration_write(
    backend: &'static dyn Backend,
) -> impl Fn(RegId) -> WriteFuture<Option<RemovedRegistration>> + Send + Sync + 'static {
    move |reg_id| {
        Box::pin(async move {
            RegistrationRemovals::new(backend)
                .remove(reg_id)
                .await
                .map(|removed| {
                    removed.map(|held| RemovedRegistration {
                        reg_id: held.reg_id,
                        client_id: held.client_id,
                        group: held.group.to_string(),
                        ops: held.ops.iter().map(ToString::to_string).collect(),
                    })
                })
                .map_err(|error| write_failure(&error, "the removal"))
        })
    }
}

/// The deletion write of this node: the deletion of a contract through its Backend and its latest revisions.
fn delete_contract_write(
    backend: &'static dyn Backend,
    latest: &'static LatestRevisions,
) -> impl Fn(ContractPackage) -> WriteFuture<ContractDeletion> + Send + Sync + 'static {
    move |package| {
        Box::pin(async move {
            match delete_contract(backend, latest, &package).await {
                Ok(deleted) => Ok(ContractDeletion::Deleted {
                    revision: deleted.revision.get(),
                    made: deleted.made,
                }),
                Err(error) => deletion_error(error),
            }
        })
    }
}

/// What the node keeps of the writes the control port makes: its audit log, and the tasks the writes and their
/// records run in, which the drain waits for.
pub struct Recording {
    pub audit: Arc<AuditLog>,
    pub tasks: WriteTasks,
    pub failures: AuthFailures,
    /// Where requests come from and how many refused credentials a source may send.
    pub source: ClientSource,
}

/// What the CLI is told to log in with: the URL of the issuer `auth.control.cli` names, its client id and the
/// scopes it asks for.
pub fn login_discovery(auth: &AuthConfig) -> Option<LoginDiscovery> {
    let control = auth.control.as_ref()?;
    let cli = control.cli.as_ref()?;
    let issuer = control
        .issuers
        .iter()
        .find(|issuer| issuer.name == cli.issuer)?;
    Some(LoginDiscovery {
        issuer: issuer.issuer.clone(),
        client_id: cli.client_id.clone(),
        scopes: cli.scopes.clone(),
        audience: cli.audience.clone(),
    })
}

/// What the Admin API's reads show of the node besides its Backend and its revisions.
pub struct Shown {
    pub canonical_config: Arc<CanonicalConfig>,
    pub listeners: Arc<[ListenerConfig]>,
    pub client_auth: Option<Arc<ClientAuth>>,
    pub seal: Arc<PayloadSeal>,
    pub node_id: NodeId,
    /// The shards of a sharded Backend; none for a Backend that is one.
    pub shards: Option<Arc<dyn ShardReport>>,
}

/// The Admin API's routes, bound to the node's contract pipeline.
pub fn admin_api(
    parts: ContractParts,
    auth: Arc<ControlAuth>,
    now: Arc<dyn Fn() -> SystemTime + Send + Sync>,
    recording: Recording,
    shown: Shown,
) -> Router {
    let Shown {
        canonical_config,
        listeners,
        client_auth,
        seal,
        node_id,
        shards,
    } = shown;
    let Recording {
        audit,
        tasks,
        failures,
        source,
    } = recording;
    let (check, push) = contract_endpoints(parts);
    let reads = AdminReads {
        audit: Read::new(audit_read(Arc::clone(&audit))),
        calls: Read::new(calls_read(parts.backend)),
        calls_shown: Read::new(calls_shown_read(parts.backend)),
        call: Read::new(call_read(parts.backend)),
        payload: Read::new(payload_read(parts.backend, parts.latest, seal)),
        config: Read::new(config_read(canonical_config)),
        counts: Read::new(counts_read(parts.backend)),
        streams: Read::new(streams_read(parts.backend)),
        ops: Read::new(ops_read(parts.backend, parts.latest, node_id)),
        op: Read::new(op_read(parts.backend, parts.latest, node_id)),
        registrations: Read::new(registrations_read(parts.backend)),
        nodes: Read::new(nodes_read(parts.backend)),
        shards: Read::new(shards_read(shards)),
        listeners: Read::new(listeners_read(listeners)),
        clients: Read::new(clients_read(client_auth)),
        dedup: Read::new(dedup_read(parts.backend)),
        contracts: Read::new(contracts_read(parts.latest)),
        contract: Read::new(contract_read(parts.latest)),
        revisions: Read::new(revisions_read(parts.backend)),
        revision: Read::new(revision_read(parts.backend, parts.latest)),
        diff: Read::new(diff_read(parts.backend, parts.latest)),
    };
    let writes = AdminWrites {
        tasks,
        cancel: Write::new(cancel_write(parts.backend)),
        cancel_matching: Write::new(cancel_matching_write(parts.backend)),
        remove_registration: Write::new(remove_registration_write(parts.backend)),
        delete_contract: Write::new(delete_contract_write(parts.backend, parts.latest)),
    };
    router(AdminApiState {
        failures,
        auth,
        check,
        push,
        now,
        audit,
        reads,
        writes,
        source,
    })
}

#[cfg(test)]
#[path = "control_port_test.rs"]
mod control_port_test;
