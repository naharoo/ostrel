//! The branches of a Broadcast that ended since a party last looked.

use std::collections::BTreeSet;

use ostrel_proto::ostrel::gateway::v1::BranchResult;

use super::lookup::Found;
use super::{Attachment, Attachments, CallRefused};

impl Attachments<'_> {
    /// The branches of the attachment's Broadcast that ended and are not in `given`, in the order of the
    /// dispatch. Nothing for a call that is not a Broadcast, one that is decided or finished, or one the Backend
    /// no longer holds: those parties get their answer from `poll`.
    ///
    /// The branches are read before the call, so a branch that comes back was read while the call had decided
    /// nothing: a decision that lands between the two reads makes the call read decided, and nothing is
    /// reported, where the other order could report a branch the decision fixed after it.
    pub async fn ended_branches(
        &self,
        attachment: &Attachment,
        given: &BTreeSet<String>,
    ) -> Result<Vec<BranchResult>, CallRefused> {
        let call_id = attachment.call_id();
        let Some(results) = self
            .backend
            .branch_results(&call_id)
            .await
            .map_err(CallRefused::Backend)?
        else {
            return Ok(Vec::new());
        };
        let record = self
            .backend
            .call(&call_id)
            .await
            .map_err(CallRefused::Backend)?;
        let undecided = match Found::of_record(call_id, record.as_ref())? {
            Found::Completed { .. } => false,
            Found::InProgress { progress, .. } => progress.pending_outcome.is_none(),
        };
        if !undecided {
            return Ok(Vec::new());
        }
        Ok(results
            .into_iter()
            .filter(|result| !given.contains(&result.group))
            .collect())
    }
}

#[cfg(test)]
#[path = "branches_test.rs"]
mod branches_test;
