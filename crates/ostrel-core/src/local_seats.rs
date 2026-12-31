//! The registrations of the Sessions this node serves, as the node's dispatch sees them: a place a call may be
//! handed to without a queue and a claim race, which the Backend still decides (`dispatch_and_claim`).

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};

use ostrel_backend::types::{Invocation, SessionId};
use ostrel_gateway_proto::identifiers::{GroupName, OpId, RegId};
use tokio::sync::mpsc;

/// What a Session says of one of its registrations when it takes a seat.
#[derive(Debug, Clone)]
pub struct SeatTerms {
    pub reg_id: RegId,
    pub session_id: SessionId,
    pub group: GroupName,
    pub ops: Vec<OpId>,
    /// The registration's credits that the seat claims with, which its Session's claims take from too.
    pub credits: Arc<UnpromisedCredits>,
}

/// The credits of a registration that no claim of its Session asked for and its seat did not take: the one
/// ledger both spend from, so that a credit the responder granted is never spent twice. The Backend's count of
/// a registration's credits is renewed only on a heartbeat, and is no guard against that.
#[derive(Debug, Default)]
pub struct UnpromisedCredits {
    state: Mutex<CreditState>,
}

#[derive(Debug, Default)]
struct CreditState {
    unpromised: u32,
    /// The credits seats took for invocations their Session has not yet booked.
    seated: u32,
    /// The responder takes no more invocations: a credit given back is not taken again.
    stopped: bool,
    /// A seat gave a credit back since the registration last claimed for one: the combined step it was taken for
    /// queued the call, or failed, and the wake of a queued call may have found the credit held meanwhile.
    given_back: bool,
    claimer: Option<Waker>,
}

impl UnpromisedCredits {
    /// The credits of a registration whose responder granted `credits` and of which nothing is promised.
    #[must_use]
    pub fn granted(credits: u32) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(CreditState {
                unpromised: credits,
                ..CreditState::default()
            }),
        })
    }

    pub fn get(&self) -> u32 {
        self.state().unpromised
    }

    /// Whether the responder takes no more invocations, so that the registration holds no credit any more.
    pub fn is_stopped(&self) -> bool {
        self.state().stopped
    }

    /// Takes every credit, for a claim that asks for that many.
    pub fn promise_all(&self) -> u32 {
        std::mem::take(&mut self.state().unpromised)
    }

    /// Settles a claim that was promised `promised` credits and took `taken` invocations: what it did not take
    /// is given back, unless the credits stopped, in the same step that spends what it took.
    pub fn settle(&self, promised: u32, taken: u32) {
        let mut state = self.state();
        let back = if state.stopped { 0 } else { promised };
        state.unpromised = state.unpromised.saturating_add(back).saturating_sub(taken);
    }

    /// Adds granted credits so that these, the ones seats took and `promised` stay within `room`. How many of
    /// `credits` had no room.
    pub fn grant(&self, credits: u32, promised: u32, room: u32) -> u32 {
        let mut state = self.state();
        let wanted = state.unpromised.saturating_add(credits);
        let limit = room.saturating_sub(promised).saturating_sub(state.seated);
        state.unpromised = wanted.min(limit);
        wanted - state.unpromised
    }

    /// Takes every credit back and keeps none given back from now on.
    pub fn stop(&self) {
        let mut state = self.state();
        state.unpromised = 0;
        state.stopped = true;
    }

    /// Spends a credit no claim asked for on an invocation another ledger's seat took. Whether there was one.
    pub fn spend_one(&self) -> bool {
        let mut state = self.state();
        if state.unpromised == 0 {
            return false;
        }
        state.unpromised -= 1;
        true
    }

    /// The Session booked an invocation a seat took a credit for.
    pub fn seated_invocation_booked(&self) {
        let mut state = self.state();
        state.seated = state.seated.saturating_sub(1);
    }

    pub(crate) fn take_for_seat(&self) -> bool {
        let mut state = self.state();
        if state.unpromised == 0 {
            return false;
        }
        state.unpromised -= 1;
        state.seated = state.seated.saturating_add(1);
        true
    }

    fn seat_gave_back(&self) {
        let mut state = self.state();
        state.seated = state.seated.saturating_sub(1);
        if state.stopped {
            return;
        }
        state.unpromised = state.unpromised.saturating_add(1);
        state.given_back = true;
        if let Some(claimer) = state.claimer.take() {
            claimer.wake();
        }
    }

    /// Ready once a seat gave a credit back since the last time it was, which the registration answers with a
    /// claim: the call the seat's step queued may otherwise wait for the claim tick.
    pub fn poll_given_back(&self, context: &mut Context<'_>) -> Poll<()> {
        let mut state = self.state();
        if std::mem::take(&mut state.given_back) {
            return Poll::Ready(());
        }
        state.claimer = Some(context.waker().clone());
        Poll::Pending
    }

    fn state(&self) -> MutexGuard<'_, CreditState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// An invocation the node claimed for a registration of one of its Sessions, which the Session delivers to its
/// Responder.
#[derive(Debug, Clone)]
pub struct LocalDelivery {
    pub reg_id: RegId,
    pub invocation: Invocation,
    /// The ledger whose credit the seat spent on it, which is the registration's only while the Session still
    /// holds the registration it was reserved from: one given up and taken again under the same id has another.
    pub spent_from: Arc<UnpromisedCredits>,
}

impl PartialEq for LocalDelivery {
    fn eq(&self, other: &Self) -> bool {
        self.reg_id == other.reg_id
            && self.invocation == other.invocation
            && Arc::ptr_eq(&self.spent_from, &other.spent_from)
    }
}

/// The seat dispatch chose, with the room it holds in the seat's channel for the invocation to be claimed and
/// the credit it is claimed with: both are taken before anything is claimed, so that a claimed invocation always
/// has a place to go and a credit its responder granted. Dropping it unused gives both back.
#[derive(Debug)]
pub struct ReservedSeat {
    reg_id: RegId,
    session_id: SessionId,
    slot: mpsc::OwnedPermit<LocalDelivery>,
    credit: SeatCredit,
}

/// The credit a reserved seat took: given back when it drops unspent.
#[derive(Debug)]
struct SeatCredit {
    credits: Arc<UnpromisedCredits>,
    spent: bool,
}

impl SeatCredit {
    fn spend(mut self) {
        self.spent = true;
    }
}

impl Drop for SeatCredit {
    fn drop(&mut self) {
        if !self.spent {
            self.credits.seat_gave_back();
        }
    }
}

/// The Session stopped reading its deliveries after the slot was reserved, so that the invocation was dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the Session no longer reads its deliveries")]
pub struct SeatClosed;

impl ReservedSeat {
    pub fn reg_id(&self) -> RegId {
        self.reg_id
    }

    pub fn session_id(&self) -> &SessionId {
        &self.session_id
    }

    /// Puts the claimed invocation in the slot.
    ///
    /// # Errors
    /// [`SeatClosed`] when the Session dropped the receiving end meanwhile; the attempt is the Backend's, whose
    /// lease lapsing is what ends it, as for a Session that dies after it took a delivery.
    pub fn deliver(self, invocation: Invocation) -> Result<(), SeatClosed> {
        let Self {
            reg_id,
            slot,
            credit,
            ..
        } = self;
        let spent_from = Arc::clone(&credit.credits);
        credit.spend();
        let deliveries = slot.send(LocalDelivery {
            reg_id,
            invocation,
            spent_from,
        });
        if deliveries.is_closed() {
            return Err(SeatClosed);
        }
        Ok(())
    }
}

/// Why `LocalSeats::reserve` found no seat, counted since the node started: each refusal is counted once, under
/// the reason that decided it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SeatRefusals {
    /// No seat of the group serves the op.
    pub no_seat: u64,
    /// Seats serve it and none of them could take a delivery: each was full, or its Session stopped reading.
    pub no_room: u64,
    /// A seat could take a delivery and its registration had no credit for one, which a claim of its Session may
    /// be holding. Counted before `no_room` where both held for different seats.
    pub no_credit: u64,
}

/// The seats of a node, shared by its dispatch and every Session.
#[derive(Default)]
pub struct LocalSeats {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    seats: BTreeMap<RegId, Seat>,
    /// The last number given to an enrolment, which is never given twice.
    issued: u64,
    /// The seat picked last for an op in a group, after which the next pick for it starts.
    last_picked: HashMap<(OpId, GroupName), RegId>,
    refusals: SeatRefusals,
}

struct Seat {
    /// The enrolment the seat belongs to: no other withdraws it.
    owner: u64,
    session_id: SessionId,
    group: GroupName,
    ops: Vec<OpId>,
    credits: Arc<UnpromisedCredits>,
    deliveries: mpsc::Sender<LocalDelivery>,
}

/// A seat held by a Session: dropping it withdraws the seat, unless a later enrolment of the registration
/// replaced it.
pub struct Enrolment {
    seats: Arc<LocalSeats>,
    reg_id: RegId,
    owner: u64,
}

impl fmt::Debug for LocalSeats {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalSeats")
            .field("refusals", &self.refusals())
            .finish_non_exhaustive()
    }
}

impl LocalSeats {
    #[must_use]
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Takes a seat for the registration `terms` names, whose deliveries go to `deliveries`.
    #[must_use]
    pub fn enrol(
        self: &Arc<Self>,
        terms: SeatTerms,
        deliveries: mpsc::Sender<LocalDelivery>,
    ) -> Enrolment {
        let mut state = self.state();
        state.issued += 1;
        let owner = state.issued;
        state.seats.insert(
            terms.reg_id,
            Seat {
                owner,
                session_id: terms.session_id,
                group: terms.group,
                ops: terms.ops,
                credits: terms.credits,
                deliveries,
            },
        );
        Enrolment {
            seats: Arc::clone(self),
            reg_id: terms.reg_id,
            owner,
        }
    }

    /// The seat of a registration of `group` that serves `op` and has room and a credit for one more delivery, the
    /// next in turn among those that do, with that room and that credit reserved. A seat that is full, has no
    /// credit or whose Session stopped reading is passed over, so that no invocation is ever claimed for a seat
    /// that cannot take it.
    pub fn reserve(&self, op: &OpId, group: &GroupName) -> Option<ReservedSeat> {
        let mut state = self.state();
        let key = (op.clone(), group.clone());
        let after = state.last_picked.get(&key).copied();
        let serving: Vec<RegId> = state
            .seats
            .iter()
            .filter(|(_, seat)| seat.group == *group && seat.ops.contains(op))
            .map(|(reg_id, _)| *reg_id)
            .collect();
        let (earlier, later): (Vec<RegId>, Vec<RegId>) = serving
            .into_iter()
            .partition(|reg_id| after.is_some_and(|last| *reg_id <= last));
        let mut seats_serving = false;
        let mut credit_missing = false;
        for reg_id in later.into_iter().chain(earlier) {
            seats_serving = true;
            let Some(seat) = state.seats.get(&reg_id) else {
                continue;
            };
            let session_id = seat.session_id.clone();
            let Ok(slot) = seat.deliveries.clone().try_reserve_owned() else {
                continue;
            };
            if !seat.credits.take_for_seat() {
                credit_missing = true;
                continue;
            }
            let credit = SeatCredit {
                credits: Arc::clone(&seat.credits),
                spent: false,
            };
            state.last_picked.insert(key, reg_id);
            return Some(ReservedSeat {
                reg_id,
                session_id,
                slot,
                credit,
            });
        }
        match (seats_serving, credit_missing) {
            (false, _) => state.refusals.no_seat += 1,
            (true, false) => state.refusals.no_room += 1,
            (true, true) => state.refusals.no_credit += 1,
        }
        None
    }

    /// Why reservations were refused so far.
    pub fn refusals(&self) -> SeatRefusals {
        self.state().refusals
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for Enrolment {
    fn drop(&mut self) {
        let mut state = self.seats.state();
        if state
            .seats
            .get(&self.reg_id)
            .is_some_and(|seat| seat.owner == self.owner)
        {
            state.seats.remove(&self.reg_id);
        }
    }
}

#[cfg(test)]
#[path = "local_seats_test.rs"]
mod local_seats_test;
