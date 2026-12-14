//! The reads the Admin API answers from: closures the node binds over its Backend, so the control port never
//! sees the Backend itself.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use ostrel_core::audit::{AuditFilter, AuditRecord, Page, Paged};
use ostrel_core::call_listing::{CallFilter, CallRecord, CallSummary};
use ostrel_core::membership_listing::GroupInfo;
use ostrel_proto::identifiers::{CallId, ContractPackage, OpId};
use ostrel_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_registry::op_policy::EffectiveOpPolicy;
use ostrel_registry::pipeline::RevisionNumber;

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

/// An op of a latest revision as the Admin API shows it: what its contract declares, what the node's config makes
/// of it, and the groups serving it now.
#[derive(Debug, Clone)]
pub struct OpView {
    pub id: OpId,
    pub contract: ContractPackage,
    pub revision: RevisionNumber,
    pub pattern: ExchangePattern,
    pub deprecated: bool,
    /// Why the op is invalid under the node's config; empty for a valid op.
    pub invalid_reasons: Vec<String>,
    /// Absent when the op's options no longer read into a policy.
    pub policy: Option<EffectiveOpPolicy>,
    pub groups: Vec<GroupInfo>,
}

/// Every read of the Admin API.
#[derive(Clone)]
pub struct AdminReads {
    /// The stored audit records the filter matches, newest first.
    pub audit: Read<(AuditFilter, Page), Paged<AuditRecord>>,
    /// The summaries of the calls the filter matches, by call id.
    pub calls: Read<(CallFilter, Page), Paged<CallSummary>>,
    /// The record of one call, if the Backend holds it.
    pub call: Read<CallId, Option<CallRecord>>,
    /// The ops of the latest revisions, by op id.
    pub ops: Read<Page, Paged<OpView>>,
    /// One op of the latest revisions.
    pub op: Read<OpId, Option<OpView>>,
}
