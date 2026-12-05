use std::collections::{BTreeMap, VecDeque};
use std::num::NonZeroU32;

use std::time::Duration;

use ostrel_backend::types::SessionId;
use ostrel_proto::identifiers::{AttemptRef, GroupName, OpId, Ts};

use super::time::due_after;

/// How long an invocation that avoids a Session is kept from it.
const AVOIDING: Duration = Duration::from_secs(1);

/// The queued invocations of every `(op, group)`. An invocation leaves its queue when it is claimed or when
/// the transition that makes it stale deletes it, so every queued invocation is of its call's current attempt.
#[derive(Debug, Default)]
pub(crate) struct QueuesState {
    queues: BTreeMap<(OpId, GroupName), VecDeque<Queued>>,
    enqueued: u64,
}

/// An invocation waiting to be claimed: the attempt of a call it delivers, in an op's group queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct QueuedInvocation {
    pub(crate) op: OpId,
    pub(crate) group: GroupName,
    pub(crate) attempt_ref: AttemptRef,
}

#[derive(Debug)]
struct Queued {
    attempt_ref: AttemptRef,
    /// The Session that may not claim the invocation while it is younger than [`AVOIDING`].
    avoid: Option<SessionId>,
    enqueued_at: Ts,
    /// Enqueue order across all queues, so heads of different queues compare by age.
    order: u64,
    expires_at: Ts,
}

impl Queued {
    fn is_claimable_by(&self, session: &SessionId, now: Ts) -> bool {
        self.expires_at > now && !self.is_avoided_by(session, now)
    }

    fn is_avoided_by(&self, session: &SessionId, now: Ts) -> bool {
        self.avoid.as_ref() == Some(session)
            && due_after(self.enqueued_at, AVOIDING).is_some_and(|until| now < until)
    }
}

impl QueuesState {
    pub(crate) fn enqueue(
        &mut self,
        invocation: QueuedInvocation,
        expires_at: Ts,
        avoid: Option<SessionId>,
        enqueued_at: Ts,
    ) {
        self.enqueued += 1;
        self.queues
            .entry((invocation.op, invocation.group))
            .or_default()
            .push_back(Queued {
                attempt_ref: invocation.attempt_ref,
                avoid,
                enqueued_at,
                order: self.enqueued,
                expires_at,
            });
    }

    pub(crate) fn remove(&mut self, invocation: &QueuedInvocation) {
        let key = (invocation.op.clone(), invocation.group.clone());
        if let Some(queue) = self.queues.get_mut(&key) {
            queue.retain(|queued| queued.attempt_ref != invocation.attempt_ref);
            if queue.is_empty() {
                self.queues.remove(&key);
            }
        }
    }

    /// Takes up to `max` invocations `session` may claim from the queues of `ops` in `group`, in rounds: each
    /// round takes the oldest claimable invocation of every op, oldest first, so a busy op cannot starve another.
    /// An invocation whose queue expiry has come stays queued for its `Queue` reaper, and one that avoids the
    /// Session stays for the others.
    pub(crate) fn take(
        &mut self,
        ops: &[OpId],
        group: &GroupName,
        session: &SessionId,
        max: NonZeroU32,
        now: Ts,
    ) -> Vec<QueuedInvocation> {
        let limit = usize::try_from(max.get()).unwrap_or(usize::MAX);
        let mut taken = Vec::new();
        while taken.len() < limit {
            let mut heads = self.claimable_heads(ops, group, session, now);
            if heads.is_empty() {
                break;
            }
            heads.sort_by_key(|head| head.order);
            for head in heads.into_iter().take(limit - taken.len()) {
                taken.extend(self.take_at(head, group));
            }
        }
        taken
    }

    fn claimable_heads(
        &self,
        ops: &[OpId],
        group: &GroupName,
        session: &SessionId,
        now: Ts,
    ) -> Vec<Head> {
        ops.iter()
            .filter_map(|op| {
                let queue = self.queues.get(&(op.clone(), group.clone()))?;
                let index = queue
                    .iter()
                    .position(|queued| queued.is_claimable_by(session, now))?;
                let order = queue.get(index)?.order;
                Some(Head {
                    op: op.clone(),
                    index,
                    order,
                })
            })
            .collect()
    }

    fn take_at(&mut self, head: Head, group: &GroupName) -> Option<QueuedInvocation> {
        let key = (head.op, group.clone());
        let queue = self.queues.get_mut(&key)?;
        let queued = queue.remove(head.index)?;
        if queue.is_empty() {
            self.queues.remove(&key);
        }
        let (op, group) = key;
        Some(QueuedInvocation {
            op,
            group,
            attempt_ref: queued.attempt_ref,
        })
    }
}

/// The oldest claimable invocation of one op's queue, by its position in that queue.
struct Head {
    op: OpId,
    index: usize,
    order: u64,
}

#[cfg(test)]
#[path = "queues_test.rs"]
mod queues_test;
