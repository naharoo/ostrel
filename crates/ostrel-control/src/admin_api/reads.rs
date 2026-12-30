//! The reads the Admin API answers from: closures the node binds over its Backend, so the control port never
//! sees the Backend itself.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use ostrel_auth::client::ClientSummary;
use ostrel_config::{CanonicalConfig, ListenerConfig};
use ostrel_core::audit::{AuditFilter, AuditRecord, Page, Paged};
use ostrel_core::call_listing::{CallFilter, CallRecord, CallSummary, CallsShown, DedupRecord};
use ostrel_core::contract_diff::RevisionDiff;
use ostrel_core::contract_listing::{ContractView, RevisionMeta, RevisionNumber};
use ostrel_core::inspection::{Clearance, Inspected, InspectionRefused, PayloadPart};
use ostrel_core::live_counts::LiveCounts;
use ostrel_core::membership_listing::{NodesAt, RegFilter, RegistrationInfo, ShardInfo};
pub use ostrel_core::op_listing::OpView;
use ostrel_core::stream_view::StreamView;
use ostrel_gateway_proto::identifiers::{CallId, ContractPackage, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;

/// What a read can fail with, as the Admin API reports it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReadError {
    /// The request named something the read refuses, such as a cursor it did not issue. The text is the problem's
    /// detail.
    #[error("{0}")]
    Invalid(String),
    /// The read could not be answered now or by this node's configuration.
    #[error("{0}")]
    Unavailable(String),
    /// The read cannot be answered while the state it asks of is as it is, so asking again changes nothing.
    #[error("{0}")]
    Conflict(String),
    /// The read failed for a reason a caller is not told.
    #[error("{0}")]
    Internal(String),
}

/// The answer of a read.
pub type ReadFuture<T> = Pin<Box<dyn Future<Output = Result<T, ReadError>> + Send>>;

/// One read: a query in, an answer out.
pub struct Read<Q, T> {
    call: Arc<dyn Fn(Q) -> ReadFuture<T> + Send + Sync>,
}

impl<Q, T> Clone for Read<Q, T> {
    fn clone(&self) -> Self {
        Self {
            call: Arc::clone(&self.call),
        }
    }
}

impl<Q, T> Read<Q, T> {
    /// A read the given function answers.
    pub fn new(call: impl Fn(Q) -> ReadFuture<T> + Send + Sync + 'static) -> Self {
        Self {
            call: Arc::new(call),
        }
    }

    pub(super) async fn read(&self, query: Q) -> Result<T, ReadError> {
        (self.call)(query).await
    }
}

/// What a payload read is asked: a call, a part, the group of a branch of a finished Broadcast, and the clearance.
pub type PayloadAsked = (CallId, PayloadPart, Option<String>, Clearance);

/// Every read of the Admin API.
#[derive(Clone)]
pub struct AdminReads {
    /// The stored audit records the filter matches, newest first.
    pub audit: Read<(AuditFilter, Page), Paged<AuditRecord>>,
    /// The summaries of the calls the filter matches, by call id.
    pub calls: Read<(CallFilter, Page), Paged<CallSummary>>,
    /// The same listing for a display: a shard that did not answer is named in the answer and its calls are missing.
    pub calls_shown: Read<(CallFilter, Page), CallsShown>,
    /// The record of one call, if the Backend holds it.
    pub call: Read<CallId, Option<CallRecord>>,
    /// One payload of a call as JSON, or why it is not shown, for an asker with the given clearance: a part, or
    /// the result of the branch of a Broadcast that the group names.
    pub payload: Read<PayloadAsked, Result<Inspected, InspectionRefused>>,
    /// The canonical rendering of the config this node runs on.
    pub config: Read<(), CanonicalConfig>,
    /// The cluster's counts now.
    pub counts: Read<(), LiveCounts>,
    /// What a streaming call's channels hold; none for a call that is not a stream.
    pub streams: Read<(CallId, ExchangePattern), Option<StreamView>>,
    /// The ops of the latest revisions, by op id.
    pub ops: Read<Page, Paged<OpView>>,
    /// One op of the latest revisions.
    pub op: Read<OpId, Option<OpView>>,
    /// The live registrations the filter matches, by registration id.
    pub registrations: Read<(RegFilter, Page), Paged<RegistrationInfo>>,
    /// The nodes the Backend lists, by node id.
    pub nodes: Read<Page, NodesAt>,
    /// The shards of the Backend, in the order of their indices.
    pub shards: Read<(), Vec<ShardInfo>>,
    /// The Listeners this node's config declares, by name.
    pub listeners: Read<Page, Paged<ListenerConfig>>,
    /// The Clients of the client registry, by id.
    pub clients: Read<Page, Paged<ClientSummary>>,
    /// The Dedup Record of an op, scope and idempotency key, if the Backend holds one.
    pub dedup: Read<(OpId, String, String), Option<DedupRecord>>,
    /// The latest revision of every contract the node holds, by package.
    pub contracts: Read<Page, Paged<ContractView>>,
    /// The latest revision of one contract, if the node holds it.
    pub contract: Read<ContractPackage, Option<ContractView>>,
    /// The revisions the Backend holds of a contract, by revision number; none when it holds none.
    pub revisions: Read<(ContractPackage, Page), Option<Paged<RevisionMeta>>>,
    /// One stored revision of a contract, if the node can read it.
    pub revision: Read<(ContractPackage, RevisionNumber), Option<ContractView>>,
    /// What differs between two revisions of a contract, the newer named first; none when the node cannot read
    /// either.
    pub diff: Read<(ContractPackage, RevisionNumber, RevisionNumber), Option<RevisionDiff>>,
}
