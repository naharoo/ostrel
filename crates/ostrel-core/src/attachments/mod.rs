//! The parties waiting on a call and what each of them finally gets.
//!
//! An attachment is node-local: the Backend holds no record of one, so the node that holds it reads the call
//! until it has an answer, and letting it go — a Detach, a closed stream, a node that died — leaves the call
//! untouched. A notification of the call's own channel wakes a waiting node early; the reads are what make it
//! converge without one.

pub mod attachment;
pub mod lookup;
pub mod waiting;

use std::time::Duration;

use ostrel_backend::Backend;
use ostrel_config::HousekeepingConfig;
use ostrel_proto::identifiers::{CallId, Ts};
use ostrel_proto::ostrel::gateway::v1::Outcome;

pub use self::attachment::{Attachment, attachment_deadline, gave_up};
pub use self::lookup::{AttachRefused, CallLookup, Finished, InProgress};
pub use self::waiting::{Step, step};
use crate::call_deadline::{DeadlineReached, reach_deadline};
use crate::node_clock::NodeClock;

/// What a party that asked to wait on a call got.
#[derive(Debug, Clone, PartialEq)]
pub enum Attached {
    /// The call had already finished: its outcome, with the response it kept.
    Finished(Finished),
    /// The call is still in progress; the attachment waits for its outcome until its own deadline.
    Waiting(Attachment),
}

/// What one read of an attachment's call produced.
#[derive(Debug, Clone, PartialEq)]
#[expect(
    clippy::large_enum_variant,
    reason = "one value per read of one call, which an outcome is the size of"
)]
pub enum Waiting {
    /// The attachment has its answer and stops waiting.
    Answered(Finished),
    /// Nothing yet; the call is read again after the duration, or as soon as it changes.
    Poll { after: Duration },
}

/// The attachments of one node: it reads calls for the parties waiting on them, and makes the transition a
/// call's own deadline calls for rather than leaving every end to a reaper.
pub struct Attachments<'a> {
    backend: &'a dyn Backend,
    clock: &'a NodeClock,
    poll_interval: Duration,
}

impl<'a> Attachments<'a> {
    pub fn new(
        backend: &'a dyn Backend,
        clock: &'a NodeClock,
        housekeeping: &HousekeepingConfig,
    ) -> Self {
        Self {
            backend,
            clock,
            poll_interval: housekeeping.poll_interval.as_duration(),
        }
    }

    /// Attaches a party to the call: it gets the outcome at once if the call has finished, else an attachment
    /// with a deadline of its own, `timeout` tightened to the call's own.
    pub async fn attach(
        &self,
        call_id: CallId,
        timeout: Option<Duration>,
    ) -> Result<Attached, AttachRefused> {
        match self.look_up(call_id).await? {
            CallLookup::Completed(outcome) => {
                Ok(Attached::Finished(self.finished(call_id, &outcome).await?))
            }
            CallLookup::InProgress(progress) => {
                let now = self.backend_now(call_id)?;
                let deadline = attachment_deadline(now, timeout, progress.timeout)
                    .map_err(|error| AttachRefused::Deadline { call_id, error })?;
                Ok(Attached::Waiting(Attachment::new(call_id, deadline)))
            }
        }
    }

    /// The call as a status read finds it.
    pub async fn look_up(&self, call_id: CallId) -> Result<CallLookup, AttachRefused> {
        let record = self
            .backend
            .call(&call_id)
            .await
            .map_err(AttachRefused::Backend)?;
        CallLookup::of_record(call_id, record.as_ref())
    }

    /// The result a finished call kept, which answers every party waiting on it.
    pub async fn finished(
        &self,
        call_id: CallId,
        completed: &Outcome,
    ) -> Result<Finished, AttachRefused> {
        let result = self
            .backend
            .result(&call_id)
            .await
            .map_err(AttachRefused::Backend)?;
        Finished::of_stored(call_id, completed, result)
    }

    /// Reads the attachment's call once.
    ///
    /// A read that finds Backend time past the call's deadline makes the deadline transition itself, which is
    /// what makes the end of a call prompt for every party instead of waiting for the `CallDeadline` reaper. An
    /// answer of `Stale` means the Backend's own clock disagrees or another node is handling it, so the
    /// attachment simply reads again.
    pub async fn poll(&self, attachment: &Attachment) -> Result<Waiting, AttachRefused> {
        let call_id = attachment.call_id();
        match self.read(attachment).await? {
            Step::ReachDeadline => {
                let reached = reach_deadline(self.backend, call_id)
                    .await
                    .map_err(AttachRefused::Backend)?;
                if reached == DeadlineReached::Stale {
                    return Ok(self.read_again());
                }
                match self.read(attachment).await? {
                    Step::ReachDeadline | Step::GaveUp | Step::Poll { .. } => Ok(self.read_again()),
                    decided @ (Step::Completed(_) | Step::Decided(_)) => {
                        self.answer(call_id, decided).await
                    }
                }
            }
            read @ (Step::Completed(_) | Step::Decided(_) | Step::GaveUp | Step::Poll { .. }) => {
                self.answer(call_id, read).await
            }
        }
    }

    /// Waits until the attachment has its answer.
    pub async fn wait(&self, attachment: &Attachment) -> Result<Finished, AttachRefused> {
        loop {
            match self.poll(attachment).await? {
                Waiting::Answered(finished) => return Ok(finished),
                Waiting::Poll { after } => tokio::time::sleep(after).await,
            }
        }
    }

    /// What the attachment does with its call as this node reads both.
    async fn read(&self, attachment: &Attachment) -> Result<Step, AttachRefused> {
        let found = self.look_up(attachment.call_id()).await?;
        let now = self.backend_now(attachment.call_id())?;
        Ok(step(&found, attachment, now, self.poll_interval))
    }

    /// The answer a step produced, reading the call's stored result where the answer is its response.
    async fn answer(&self, call_id: CallId, step: Step) -> Result<Waiting, AttachRefused> {
        Ok(match step {
            Step::Completed(outcome) => Waiting::Answered(self.finished(call_id, &outcome).await?),
            Step::Decided(outcome) => Waiting::Answered(Finished::of_outcome(outcome)),
            Step::GaveUp => Waiting::Answered(Finished::of_outcome(gave_up(call_id))),
            Step::Poll { after } => Waiting::Poll { after },
            Step::ReachDeadline => self.read_again(),
        })
    }

    /// Nothing to answer yet: the call is read again a poll interval from now.
    fn read_again(&self) -> Waiting {
        Waiting::Poll {
            after: self.poll_interval,
        }
    }

    /// Backend time as this node reads it. A node whose clock leaves the Backend's range cannot say when any
    /// attachment runs out, so it refuses rather than guess.
    fn backend_now(&self, call_id: CallId) -> Result<Ts, AttachRefused> {
        self.clock
            .backend_now()
            .map_err(|_out_of_range| AttachRefused::BackendTimeOutOfRange { call_id })
    }
}

#[cfg(test)]
#[path = "mod_test.rs"]
mod mod_test;
