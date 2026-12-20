//! The names of the request and response message types of an op, which an invocation tells its responder.

use ostrel_backend::Backend;
use ostrel_backend::types::RevisionNumber;
use ostrel_gateway_proto::identifiers::OpId;
use ostrel_registry::latest_revisions::{LatestRevisions, LoadedOp, OpValidity};

/// The fully qualified names of the request and response message types of an op. Both are empty where the node
/// cannot read the op's revision.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InvocationTypes {
    pub request: String,
    pub response: String,
}

/// The types `op` declares in `revision`, the one its call was admitted under. A revision other than the latest
/// is read from the Backend once and kept, and so is the finding that the node cannot read it.
///
/// A revision that cannot be read (never another revision's types: a wrong name is worse than none), an op it
/// does not have, an op that is invalid and a Backend that could not be read give empty types and never an
/// error: the attempt is claimed already, and a missing name must not lose it.
pub async fn invocation_types(
    backend: &dyn Backend,
    latest: &LatestRevisions,
    op: &OpId,
    revision: RevisionNumber,
) -> InvocationTypes {
    let revision = match latest
        .admitted_revision(backend, op.package(), revision)
        .await
    {
        Ok(Some(revision)) => revision,
        Ok(None) => return InvocationTypes::default(),
        Err(error) => {
            tracing::warn!(%error, %op, "the types of an invocation could not be read");
            return InvocationTypes::default();
        }
    };
    let Some(OpValidity::Valid(valid)) = revision.op(op).map(LoadedOp::validity) else {
        return InvocationTypes::default();
    };
    InvocationTypes {
        request: valid.request_schema().message().full_name().to_owned(),
        response: valid.response_schema().message().full_name().to_owned(),
    }
}
