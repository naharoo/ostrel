use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use ostrel_backend::types::{QueueGroup, SessionId};
use ostrel_proto::identifiers::{AttemptRef, GroupName, OpId, Ts};

use super::time::due_after;

/// How long an invocation that avoids a Session is kept from it.
const AVOIDING: Duration = Duration::from_secs(1);

/// The queued invocations of every op, in one queue for each of its groups and one unassigned queue any group
/// may claim from. An invocation leaves its queue when it is claimed or when the transition that makes it stale
/// deletes it, so every queued invocation is of its call's current attempt.
#[derive(Debug, Default)]
pub(crate) struct QueuesState {
    queues: BTreeMap<(OpId, Place), VecDeque<Queued>>,
    enqueued: u64,
}

/// A queue's group, ordered so that queues can be keyed by it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Place {
    Group(GroupName),
    Unassigned,
}

impl From<&QueueGroup> for Place {
    fn from(group: &QueueGroup) -> Self {
        match group {
            QueueGroup::Group(group) => Self::Group(group.clone()),
            QueueGroup::Unassigned => Self::Unassigned,
        }
    }
}

/// An invocation waiting to be claimed: the attempt of a call it delivers, in an op's group queue or in its
/// unassigned queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct QueuedInvocation {
    pub(crate) op: OpId,
    pub(crate) group: QueueGroup,
    pub(crate) attempt_ref: AttemptRef,
}

#[derive(Debug)]
struct Queued {
    attempt_ref: AttemptRef,
    /// The Session that may not claim the invocation while it is younger than [`AVOIDING`].
    avoid: Option<SessionId>,
    /// The groups whose registrations may claim an unassigned invocation; any group when there is none.
    allowed_groups: Option<Vec<GroupName>>,
    enqueued_at: Ts,
    /// Enqueue order across all queues, so heads of different queues compare by age.
    order: u64,
    expires_at: Ts,
}

impl Queued {
    fn is_claimable_by(&self, session: &SessionId, group: &GroupName, now: Ts) -> bool {
        self.expires_at > now && !self.is_avoided_by(session, now) && self.allows(group)
    }

    fn allows(&self, group: &GroupName) -> bool {
        self.allowed_groups
            .as_ref()
            .is_none_or(|allowed| allowed.contains(group))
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
        allowed_groups: Option<Vec<GroupName>>,
        enqueued_at: Ts,
    ) {
        self.enqueued += 1;
        self.queues
            .entry((invocation.op, Place::from(&invocation.group)))
            .or_default()
            .push_back(Queued {
                attempt_ref: invocation.attempt_ref,
                avoid,
                allowed_groups,
                enqueued_at,
                order: self.enqueued,
                expires_at,
            });
    }

    pub(crate) fn remove(&mut self, invocation: &QueuedInvocation) {
        let key = (invocation.op.clone(), Place::from(&invocation.group));
        if let Some(queue) = self.queues.get_mut(&key) {
            queue.retain(|queued| queued.attempt_ref != invocation.attempt_ref);
            if queue.is_empty() {
                self.queues.remove(&key);
            }
        }
    }

    /// Takes one round for `session`'s registration in `group` of `ops`: the oldest invocation of each op that
    /// the registration may claim and `admits` accepts, oldest first, up to `room` of them, so a busy op cannot
    /// starve another. An op's candidates are its queue of the group and its unassigned queue. An invocation
    /// whose queue expiry has come stays queued for its `Queue` reaper, one that avoids the Session stays for the
    /// others, and so does one `admits` refuses.
    pub(crate) fn take_round(
        &mut self,
        taker: &Taker<'_>,
        room: usize,
        admits: impl Fn(&OpId, &AttemptRef) -> bool,
    ) -> Vec<QueuedInvocation> {
        let mut heads = self.claimable_heads(taker, &admits);
        heads.sort_by_key(|head| head.order);
        heads
            .into_iter()
            .take(room)
            .filter_map(|head| self.take_at(head))
            .collect()
    }

    fn claimable_heads(
        &self,
        taker: &Taker<'_>,
        admits: &impl Fn(&OpId, &AttemptRef) -> bool,
    ) -> Vec<Head> {
        let places = [Place::Group(taker.group.clone()), Place::Unassigned];
        taker
            .ops
            .iter()
            .filter_map(|op| {
                places
                    .iter()
                    .filter_map(|place| {
                        let queue = self.queues.get(&(op.clone(), place.clone()))?;
                        let (index, queued) = queue.iter().enumerate().find(|(_, queued)| {
                            queued.is_claimable_by(taker.session, taker.group, taker.now)
                                && admits(op, &queued.attempt_ref)
                        })?;
                        Some(Head {
                            op: op.clone(),
                            place: place.clone(),
                            index,
                            order: queued.order,
                        })
                    })
                    .min_by_key(|head| head.order)
            })
            .collect()
    }

    fn take_at(&mut self, head: Head) -> Option<QueuedInvocation> {
        let key = (head.op, head.place);
        let queue = self.queues.get_mut(&key)?;
        let queued = queue.remove(head.index)?;
        if queue.is_empty() {
            self.queues.remove(&key);
        }
        let (op, place) = key;
        Some(QueuedInvocation {
            op,
            group: match place {
                Place::Group(group) => QueueGroup::Group(group),
                Place::Unassigned => QueueGroup::Unassigned,
            },
            attempt_ref: queued.attempt_ref,
        })
    }
}

/// Who takes from the queues: the registration's ops and group, the Session it claims for and the time.
pub(crate) struct Taker<'a> {
    pub(crate) ops: &'a [OpId],
    pub(crate) group: &'a GroupName,
    pub(crate) session: &'a SessionId,
    pub(crate) now: Ts,
}

/// The oldest claimable invocation of one op, by its queue and its position in that queue.
struct Head {
    op: OpId,
    place: Place,
    index: usize,
    order: u64,
}

#[cfg(test)]
#[path = "queues_test.rs"]
mod queues_test;
