use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use ostrel_backend::CLAIM_PASS_BOUND;
use ostrel_backend::types::{InstancePreference, QueueGroup, Registration, SessionId};
use ostrel_gateway_proto::identifiers::{AttemptRef, GroupName, OpId};
use ostrel_values::Ts;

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
pub(crate) enum Place {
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
    /// The labels a claimer should carry, and how long a claimer without them is kept from the invocation.
    prefer: Option<InstancePreference>,
}

impl Queued {
    fn is_claimable_by(&self, taker: &Taker<'_>) -> bool {
        self.expires_at > taker.now
            && !self.is_avoided_by(taker.session, taker.now)
            && self.allows(taker.group)
            && !self.is_deferred_from(taker)
    }

    /// Whether the invocation prefers registrations the claimer is not one of, and is younger than its wait.
    fn is_deferred_from(&self, taker: &Taker<'_>) -> bool {
        self.prefer.as_ref().is_some_and(|prefer| {
            !prefer.prefers(taker.labels)
                && due_after(self.enqueued_at, prefer.wait).is_some_and(|until| taker.now < until)
        })
    }

    fn allows(&self, group: &GroupName) -> bool {
        self.allowed_groups
            .as_ref()
            .is_none_or(|allowed| allowed.contains(group))
    }

    /// Whether the invocation is kept from `session` alone: another registration of `group` may take it now.
    fn is_kept_from(&self, taker: &Taker<'_>) -> bool {
        self.expires_at > taker.now
            && self.allows(taker.group)
            && (self.is_avoided_by(taker.session, taker.now) || self.is_deferred_from(taker))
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
        prefer: Option<InstancePreference>,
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
                prefer,
            });
    }

    /// How many invocations each queue holds, whether or not their queue expiry has come; a queue that holds
    /// none has no entry.
    pub(crate) fn depths(&self) -> BTreeMap<(OpId, QueueGroup), u64> {
        self.queues
            .iter()
            .filter(|(_, queue)| !queue.is_empty())
            .map(|((op, place), queue)| {
                let group = match place {
                    Place::Group(group) => QueueGroup::Group(group.clone()),
                    Place::Unassigned => QueueGroup::Unassigned,
                };
                ((op.clone(), group), queue.len() as u64)
            })
            .collect()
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
    /// others, and so does one `admits` refuses. Each queue is read through `sweep`, which passes over at most
    /// `CLAIM_PASS_BOUND` entries of it.
    pub(crate) fn take_round(
        &mut self,
        sweep: &mut Sweep,
        taker: &Taker<'_>,
        room: usize,
        admits: impl Fn(&OpId, &AttemptRef) -> bool,
    ) -> Vec<QueuedInvocation> {
        let mut heads = self.claimable_heads(sweep, taker, &admits);
        heads.sort_by_key(|head| head.order);
        heads
            .into_iter()
            .take(room)
            .filter_map(|head| {
                let key = (head.op.clone(), head.place.clone());
                let removed = self.take_at(head)?;
                sweep.consumed(&key, removed.order);
                Some(removed.invocation)
            })
            .collect()
    }

    /// The ops that have a candidate `limited` says of, among the up to `room` the claim would take, found by
    /// following it without taking anything.
    pub(crate) fn limited_ops_in_reach(
        &self,
        mut sweep: Sweep,
        taker: &Taker<'_>,
        room: usize,
        limited: impl Fn(&OpId, &AttemptRef) -> bool,
    ) -> std::collections::BTreeSet<OpId> {
        let found = std::cell::RefCell::new(std::collections::BTreeSet::new());
        let admits = |op: &OpId, attempt: &AttemptRef| {
            if limited(op, attempt) {
                found.borrow_mut().insert(op.clone());
            }
            true
        };
        let mut followed = 0;
        while followed < room {
            let mut heads = self.claimable_heads(&mut sweep, taker, &admits);
            heads.sort_by_key(|head| head.order);
            let round: Vec<Head> = heads.into_iter().take(room - followed).collect();
            if round.is_empty() {
                break;
            }
            for head in round {
                sweep.consumed(&(head.op, head.place), head.order);
                followed += 1;
            }
        }
        found.into_inner()
    }

    /// Whether any invocation waits for `ops` in the queue of `group` or in the unassigned queue, claimable by
    /// the claimer or not: a claim that finds one it may not take says it passed it over.
    pub(crate) fn has_queued(&self, ops: &[OpId], group: &GroupName) -> bool {
        ops.iter().any(|op| {
            self.queues
                .contains_key(&(op.clone(), Place::Group(group.clone())))
                || self.queues.contains_key(&(op.clone(), Place::Unassigned))
        })
    }

    /// Whether some invocation of `op` that the claimer may claim and `admits` accepts waits in the claimer's
    /// group queue or in the unassigned queue, or whether that cannot be shown to be false without reading more
    /// than a claim reads.
    pub(crate) fn has_claimable(
        &self,
        taker: &Taker<'_>,
        admits: &impl Fn(&OpId, &AttemptRef) -> bool,
    ) -> bool {
        let mut sweep = Sweep::begin(Positions::default());
        !self.claimable_heads(&mut sweep, taker, admits).is_empty()
            || sweep
                .scans
                .values()
                .any(|scan| scan.reading == Reading::StoppedAtBound)
    }

    fn claimable_heads(
        &self,
        sweep: &mut Sweep,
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
                        let key = (op.clone(), place.clone());
                        self.peek(sweep, &key, taker, admits)
                    })
                    .min_by_key(|head| head.order)
            })
            .collect()
    }

    /// The next claimable entry of one queue that the sweep has not passed or taken, reading forward and
    /// passing over what the claimer may not take, until the queue ends or the bound is reached.
    fn peek(
        &self,
        sweep: &mut Sweep,
        key: &QueueKey,
        taker: &Taker<'_>,
        admits: &impl Fn(&OpId, &AttemptRef) -> bool,
    ) -> Option<Head> {
        let queue = self.queues.get(key);
        let scan = sweep.scan(key);
        if let Some(head) = scan.head.take() {
            let still_admitted = queue
                .and_then(|queue| queue.iter().find(|queued| queued.order == head.order))
                .is_some_and(|queued| admits(&key.0, &queued.attempt_ref));
            if still_admitted {
                scan.head = Some(head.clone());
                return Some(head);
            }
            scan.pass(head.order)?;
        }
        if scan.reading != Reading::Open {
            return None;
        }
        loop {
            let Some(queued) = queue.and_then(|queue| scan.next_after(queue)) else {
                scan.reading = Reading::Ended;
                return None;
            };
            if queued.is_claimable_by(taker) && admits(&key.0, &queued.attempt_ref) {
                let head = Head {
                    op: key.0.clone(),
                    place: key.1.clone(),
                    order: queued.order,
                };
                scan.after = Some(queued.order);
                scan.head = Some(head.clone());
                return Some(head);
            }
            if queued.is_kept_from(taker) {
                scan.kept_from_the_session = true;
            }
            scan.pass(queued.order)?;
        }
    }

    fn take_at(&mut self, head: Head) -> Option<Taken> {
        let key = (head.op, head.place);
        let queue = self.queues.get_mut(&key)?;
        let index = queue.iter().position(|queued| queued.order == head.order)?;
        let queued = queue.remove(index)?;
        if queue.is_empty() {
            self.queues.remove(&key);
        }
        let (op, place) = key;
        Some(Taken {
            order: queued.order,
            invocation: QueuedInvocation {
                op,
                group: match place {
                    Place::Group(group) => QueueGroup::Group(group),
                    Place::Unassigned => QueueGroup::Unassigned,
                },
                attempt_ref: queued.attempt_ref,
            },
        })
    }
}

pub(crate) type QueueKey = (OpId, Place);

/// Where a claim that goes on leaves a queue it has already read: after the entry of this enqueue order, which
/// need no longer be in the queue, or at its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Position {
    After(u64),
    Ended,
}

/// Where each queue a claim stopped at the bound was left: what the continuation of the claim says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Positions(pub(crate) BTreeMap<QueueKey, Position>);

impl Positions {
    /// Whether every queue the positions name is one the registration reads: a queue of one of its ops, in its
    /// own group or the unassigned one.
    pub(crate) fn are_served_by(&self, registration: &Registration) -> bool {
        self.0.keys().all(|(op, place)| {
            registration.ops.contains(op)
                && match place {
                    Place::Group(group) => *group == registration.group,
                    Place::Unassigned => true,
                }
        })
    }
}

/// One claim's reading of the queues of its registration: each queue is read once, forward from the position
/// its continuation gives it or from its head, passing over at most `CLAIM_PASS_BOUND` entries of it.
#[derive(Debug)]
pub(crate) struct Sweep {
    start: Positions,
    scans: BTreeMap<QueueKey, QueueScan>,
}

#[derive(Debug, PartialEq, Eq)]
enum Reading {
    Open,
    Ended,
    StoppedAtBound,
}

#[derive(Debug)]
struct QueueScan {
    after: Option<u64>,
    last_examined: Option<u64>,
    passed: u32,
    head: Option<Head>,
    reading: Reading,
    /// Whether the scan met an invocation that only the claimer's Session is kept from.
    kept_from_the_session: bool,
}

impl QueueScan {
    fn begin(position: Option<Position>) -> Self {
        let (after, reading) = match position {
            Some(Position::After(order)) => (Some(order), Reading::Open),
            Some(Position::Ended) => (None, Reading::Ended),
            None => (None, Reading::Open),
        };
        Self {
            after,
            last_examined: None,
            passed: 0,
            head: None,
            reading,
            kept_from_the_session: false,
        }
    }

    fn next_after<'q>(&self, queue: &'q VecDeque<Queued>) -> Option<&'q Queued> {
        let first = match self.after {
            Some(after) => queue.partition_point(|queued| queued.order <= after),
            None => 0,
        };
        queue.get(first)
    }

    /// Passes over the entry of enqueue order `order`; `None`, leaving the entry for the next claim, once the
    /// bound is reached.
    fn pass(&mut self, order: u64) -> Option<()> {
        if self.passed >= CLAIM_PASS_BOUND {
            self.reading = Reading::StoppedAtBound;
            return None;
        }
        self.passed += 1;
        self.after = Some(order);
        self.last_examined = Some(order);
        Some(())
    }
}

impl Sweep {
    /// A reading that starts each queue where `start` says, at its head where it says nothing.
    pub(crate) fn begin(start: Positions) -> Self {
        Self {
            start,
            scans: BTreeMap::new(),
        }
    }

    fn scan(&mut self, key: &QueueKey) -> &mut QueueScan {
        let position = self.start.0.get(key).copied();
        self.scans
            .entry(key.clone())
            .or_insert_with(|| QueueScan::begin(position))
    }

    /// Whether some queue the claim read held an invocation that only the claimer's Session is kept from.
    pub(crate) fn met_an_invocation_kept_from_the_session(&self) -> bool {
        self.scans.values().any(|scan| scan.kept_from_the_session)
    }

    fn consumed(&mut self, key: &QueueKey, order: u64) {
        let scan = self.scan(key);
        scan.head = None;
        scan.last_examined = Some(order);
    }

    /// Where the claim's next one goes on, if some queue was left at the bound: the position of every queue this
    /// claim read, and of the others where it was given one. `None` when no queue was left at the bound.
    pub(crate) fn finish(self) -> Option<Positions> {
        let stopped = self
            .scans
            .values()
            .any(|scan| scan.reading == Reading::StoppedAtBound);
        if !stopped {
            return None;
        }
        let mut positions = self.start.0;
        for (key, scan) in self.scans {
            match (scan.reading, scan.last_examined) {
                (Reading::Ended, _) => {
                    positions.insert(key, Position::Ended);
                }
                (_, Some(at)) => {
                    positions.insert(key, Position::After(at));
                }
                (_, None) => {}
            }
        }
        Some(Positions(positions))
    }
}

struct Taken {
    order: u64,
    invocation: QueuedInvocation,
}

/// Who takes from the queues: the registration's ops and group, the Session it claims for and the time.
pub(crate) struct Taker<'a> {
    pub(crate) ops: &'a [OpId],
    pub(crate) group: &'a GroupName,
    pub(crate) session: &'a SessionId,
    pub(crate) labels: &'a BTreeMap<String, String>,
    pub(crate) now: Ts,
}

/// The oldest claimable invocation of one op, by its queue and its enqueue order.
#[derive(Debug, Clone)]
struct Head {
    op: OpId,
    place: Place,
    order: u64,
}

#[cfg(test)]
#[path = "queues_test.rs"]
mod queues_test;
