//! The branches of a Broadcast a party is sent in the wake that reads its call.

use std::collections::BTreeSet;

use ostrel_gateway_proto::identifiers::Ts;
use ostrel_gateway_proto::ostrel::gateway::v1::{BranchResult, Progress};

use crate::backend_read::read_once_more;
use crate::sealed_result::{Opening, ResultHome, open_branch};

use super::{Attachment, Attachments, CallRefused, Waiting, lookup};

/// What one wake of an attachment produced: the branches to send before anything else, and what the wake
/// tells the party to do next.
#[derive(Debug, Clone, PartialEq)]
pub struct Polled {
    pub branches: Vec<BranchResult>,
    pub waiting: Waiting,
    pub progress: Option<Reported>,
}

/// The latest progress report a call's record holds, with Backend time of the read that found it.
#[derive(Debug, Clone, PartialEq)]
pub struct Reported {
    pub report: Progress,
    pub read_at: Ts,
}

impl Attachments<'_> {
    /// Reads the attachment's call once, as [`Self::poll`] does, and with it the latest progress report its
    /// record holds, for a party that is sent progress and no branch. The read of a Broadcast's branches is
    /// not made: the cost is the one read of the call, whatever the call is.
    pub async fn poll_with_progress(&self, attachment: &Attachment) -> Result<Polled, CallRefused> {
        let (waiting, progress) = self.poll_reporting(attachment).await?;
        Ok(Polled {
            branches: Vec::new(),
            waiting,
            progress,
        })
    }

    /// Reads the attachment's call once, as [`Self::poll`] does, and with it the branches of a Broadcast the
    /// party is to be sent: one frame per branch its answer carries, so that a party that is not yet given a
    /// branch gets it before the answer.
    ///
    /// While the call runs, the branches are the ones that ended and are not in `given`. At the answer they
    /// are the branches of the answer not in `given`, the very value the answer carries, in the order of the
    /// dispatch. A wake that ends in a give-up carries none, and one the call refuses is an error.
    ///
    /// The branches are read before the call, so a branch list that comes back was read while the call had
    /// decided nothing, and a decision that lands between the two reads makes the one read of the call answer
    /// with the decided branches, from which the earlier list is dropped. A call that is not a Broadcast costs
    /// the one read of the call, but for the first poll of a caller that joined the call, which reads it once more
    /// for its kind and keeps the answer; a Broadcast costs the read of its branches besides.
    pub async fn poll_with_branches(
        &self,
        attachment: &Attachment,
        given: &BTreeSet<String>,
    ) -> Result<Polled, CallRefused> {
        if !self.is_broadcast(attachment).await? {
            let (waiting, progress) = self.poll_reporting(attachment).await?;
            return Ok(Polled {
                branches: Vec::new(),
                waiting,
                progress,
            });
        }
        let call_id = attachment.call_id();
        let ended = read_once_more(|| self.backend.branch_results(&call_id, given))
            .await
            .map_err(CallRefused::Backend)?;
        let (waiting, progress, home) = self.poll_homed(attachment).await?;
        let branches = match &waiting {
            Waiting::Answered(finished) => finished.unsent_branches(given),
            Waiting::Poll { .. } => {
                let call_id = attachment.call_id().to_string();
                let mut opened = Vec::new();
                for result in ended
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|result| !given.contains(&result.group))
                {
                    opened.push(self.opened_branch(&home, &call_id, result).await);
                }
                opened
            }
        };
        Ok(Polled {
            branches,
            waiting,
            progress,
        })
    }
}

impl Attachments<'_> {
    async fn opened_branch(
        &self,
        home: &ResultHome,
        call_id: &str,
        branch: BranchResult,
    ) -> BranchResult {
        let opening = Opening::waiting(&self.seal, self.clock);
        if opening.is_enabled() {
            open_branch(&opening, home, call_id, branch).await
        } else {
            branch
        }
    }

    /// Whether the attachment's call is a Broadcast: what the attachment knows, or else what the status of the
    /// call says, read by the one rule an attach uses.
    async fn is_broadcast(&self, attachment: &Attachment) -> Result<bool, CallRefused> {
        if let Some(known) = attachment.broadcast_known() {
            return Ok(known);
        }
        let call_id = attachment.call_id();
        let status = read_once_more(|| self.backend.call_status(&call_id))
            .await
            .map_err(CallRefused::Backend)?
            .ok_or(CallRefused::NotFound { call_id })?;
        let broadcast = lookup::is_broadcast_status(&status);
        attachment.learn_broadcast(broadcast);
        Ok(broadcast)
    }
}

#[cfg(test)]
#[path = "branches_test.rs"]
mod branches_test;
