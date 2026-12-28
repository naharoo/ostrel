use std::time::Duration;

use ostrel_gateway_proto::identifiers::{CallId, GroupName, OpId};
use ostrel_values::Ts;

use super::calls::Admission;
use super::calls::Claimed;
use super::dispatch_claim::DispatchedClaim;
use super::quota::QuotaTerms;

/// Names one request of a router to reserve places, so that a reservation or a release delivered twice is one claim
/// on a place and a place another request still claims is never freed by this one.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ReservationRequestId(String);

impl ReservationRequestId {
    /// The request as the text it is sent in.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The `sequence`th request of the router that `router` names.
    #[must_use]
    pub fn new(router: &str, sequence: u64) -> Self {
        Self(format!("{router}/{sequence}"))
    }
}

/// A holder's request to take a place under a quota on the shard that enforces it, before the shard that holds the
/// holder's call admits it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuotaReservation {
    pub terms: QuotaTerms,
    /// The call the place is taken for; asking again with the same holder attaches to the place it holds.
    pub holder: CallId,
    /// The request that claims the place; asking again with the same request claims it once.
    pub request: ReservationRequestId,
    /// How long the place is held while nobody confirms it, read on the clock of the shard that enforces the quota.
    pub lease: Duration,
}

/// What a [`QuotaReservation`] came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reserved {
    /// The holder has its place, new or already held.
    Taken,
    /// The quota has no place for the holder; nothing was taken.
    Refused {
        /// How long until a rate quota admits the holder; zero for a concurrency quota.
        retry_after: Duration,
        /// The holders whose places are confirmed, which only the end of their calls frees: the caller asks
        /// whether those calls still hold their slots and releases the places of those that do not.
        confirmed_holders: Vec<CallId>,
        /// The holders whose lease has lapsed without a confirmation. The shard never frees such a place by
        /// itself: the caller confirms it if the holder's call exists and releases it if it does not, so that a
        /// call whose admission landed but whose confirmation did not keeps its slot.
        lapsed_holders: Vec<CallId>,
    },
}

/// Where a place under a concurrency quota stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoldState {
    /// Taken for an admission that has not confirmed it. Once `lapsed` its lease has passed on the clock of the
    /// shard that enforces the quota: only then may a sweep decide its fate.
    Reserved { lapsed: bool },
    /// Confirmed: it lasts until the call ends.
    Confirmed,
}

/// A place a call holds under a concurrency quota the shard enforces for calls of other shards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotHold {
    pub key_hash: [u8; 32],
    pub holder: CallId,
    pub state: HoldState,
}

/// Where a listing of holds resumes: the holds after this one, in the order of quota key and holder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotHoldCursor {
    pub key_hash: [u8; 32],
    pub holder: CallId,
}

/// What confirming a place came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confirmation {
    /// The place is the holder's and lasts as long as its call, or, for a rate quota, as its lease.
    Confirmed,
    /// The holder holds no place under the key: it was given back or reclaimed. The call it was taken for, if it
    /// was admitted, runs without one, so the caller takes the place again or fails loudly.
    Missing,
}

/// What the shard of a call may assume about the key of the call it is asked to admit after the places of its
/// quotas were taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    /// The places of every quota of the call were reserved: a new call is made.
    Reserved,
    /// The call attaches to a call that holds its key and reserved no concurrency place: the key must still be
    /// held when the admission runs.
    Attaching,
}

/// What `admit_placed` came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlacedAdmission {
    Admitted(Admission),
    /// The call was to attach to the call that held its key, which holds it no more: nothing was written and the
    /// caller starts over, reserving the places a new call needs.
    KeyFree,
}

/// What fencing the admission of a call found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fence {
    /// The shard holds a record of the call: its place under a quota is kept.
    Exists,
    /// The shard holds no record of the call and now refuses to admit it: its place under a quota may be freed.
    Fenced,
}

/// What taking a credit of a registration came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CreditTaken {
    /// A credit was taken for the claim.
    Taken,
    /// The claim held a credit already, taken by a send of it that came before: whatever that send did with the
    /// credit stands, and this send does not give it back.
    Held,
    NoCredits,
    RegistrationNotLive,
}

/// What the router of shards decided about the credits of the registration a step claims for, before the shard
/// of the call makes the step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CreditDecision {
    /// A credit was taken where the registration's credits are kept: the step does not ask its own copy.
    Granted,
    /// No credit is left where they are kept: the step answers as its own copy answered with none.
    Exhausted,
}

/// What the shard of a call knows of the admission of a call before it is made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdmissionPeek {
    /// The admission was made, or its answer was kept: this is the answer a repeat of it gets.
    Answered(Admission),
    /// The call claims a key that a call which lives holds, so admitting it attaches to that call or conflicts
    /// with it and takes no slot of a concurrency quota.
    KeyHeld(CallId),
    /// Admitting the call makes a new call.
    Open,
}

/// What the router of shards tells a shard, when it lets the shard claim for a group, about the attempts of the
/// ops that the group's limit counts and that run on other shards: a limited candidate is started only when its op
/// is named here, as then the router holds the lock that makes the sum it read last. An op named with
/// `u32::MAX` has no room. A room is good until a time of the clock of the shard it is given to, which the router
/// read from that shard before it took the locks, so that a lock that lapsed meanwhile is never relied on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GroupRoom {
    elsewhere: std::collections::BTreeMap<(OpId, GroupName), u32>,
    good_until: Option<Ts>,
}

impl GroupRoom {
    #[must_use]
    pub fn with_running_elsewhere(mut self, op: OpId, group: GroupName, running: u32) -> Self {
        self.elsewhere.insert((op, group), running);
        self
    }

    /// The room as a shard that reads `now` on its own clock must take it: this room while it is good, and no room
    /// at all once `now` has reached the end of it.
    #[must_use]
    pub fn at(&self, now: Ts) -> Self {
        match self.good_until {
            Some(until) if now >= until => Self::default(),
            Some(_) | None => self.clone(),
        }
    }

    /// The room ends at `until` on the clock of the shard it is given to.
    #[must_use]
    pub fn good_until(mut self, until: Ts) -> Self {
        self.good_until = Some(until);
        self
    }

    /// Where the room ends on the clock of the shard it is given to, if it does.
    #[must_use]
    pub fn ends_at(&self) -> Option<Ts> {
        self.good_until
    }

    /// The op and group of each entry of the room with how many attempts of them run on the other shards.
    pub fn entries(&self) -> impl ExactSizeIterator<Item = (&OpId, &GroupName, u32)> {
        self.elsewhere
            .iter()
            .map(|((op, group), running)| (op, group, *running))
    }

    /// Whether the room names no op.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.elsewhere.is_empty()
    }

    /// How many attempts of `op` run in `group` on the other shards, if the router said.
    #[must_use]
    pub fn running_elsewhere(&self, op: &OpId, group: &GroupName) -> Option<u32> {
        self.elsewhere.get(&(op.clone(), group.clone())).copied()
    }
}

/// What a claim made without room for the limited candidates it met came to.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GatedClaim {
    pub claimed: Claimed,
    /// The ops, with their group, whose limited candidates the claim passed over for want of a [`GroupRoom`]
    /// naming them.
    pub wanting: Vec<(OpId, GroupName)>,
}

/// What a combined dispatch and claim made without room for the limited call came to.
#[derive(Debug, Clone, PartialEq)]
pub enum GatedDispatch {
    Answered(Box<DispatchedClaim>),
    /// The call has a group limit and the step knows nothing of the attempts of its op on other shards: nothing
    /// was written, and the router asks again with the room it holds.
    Wanting {
        op: OpId,
        group: GroupName,
    },
}

impl GatedDispatch {
    #[must_use]
    pub fn answered(answer: DispatchedClaim) -> Self {
        Self::Answered(Box::new(answer))
    }
}
