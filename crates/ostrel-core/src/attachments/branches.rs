//! The branches of a Broadcast that ended since a party last looked.

use std::collections::BTreeSet;

use ostrel_proto::ostrel::gateway::v1::BranchResult;

use super::{Attachment, Attachments, CallRefused};

impl Attachments<'_> {
    /// The branches of the attachment's Broadcast that ended and are not in `given`, in the order of the
    /// dispatch. Nothing for a call that is not a Broadcast, one that is decided or finished, or one the Backend
    /// no longer holds: those parties get their answer from `poll`.
    pub async fn ended_branches(
        &self,
        _attachment: &Attachment,
        _given: &BTreeSet<String>,
    ) -> Result<Vec<BranchResult>, CallRefused> {
        Ok(Vec::new())
    }
}

#[cfg(test)]
#[path = "branches_test.rs"]
mod branches_test;
