//! The registrations of the Sessions this node serves, as the node's dispatch sees them: a place a call may be
//! handed to without a queue and a claim race, which the Backend still decides (`dispatch_and_claim`).

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ostrel_backend::types::{Invocation, SessionId};
use ostrel_proto::identifiers::{GroupName, OpId, RegId};
use tokio::sync::mpsc;

/// What a Session says of one of its registrations when it takes a seat.
#[derive(Debug, Clone)]
pub struct SeatTerms {
    pub reg_id: RegId,
    pub session_id: SessionId,
    pub group: GroupName,
    pub ops: Vec<OpId>,
}

/// An invocation the node claimed for a registration of one of its Sessions, which the Session delivers to its
/// Responder.
#[derive(Debug, Clone, PartialEq)]
pub struct LocalDelivery {
    pub reg_id: RegId,
    pub invocation: Invocation,
}

/// The seat dispatch chose, with the room it holds in the seat's channel for the invocation to be claimed: the
/// slot is taken before anything is claimed, so that a claimed invocation always has a place to go. Dropping it
/// gives the slot back.
#[derive(Debug)]
pub struct ReservedSeat {
    reg_id: RegId,
    session_id: SessionId,
    slot: mpsc::OwnedPermit<LocalDelivery>,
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
        let reg_id = self.reg_id;
        let deliveries = self.slot.send(LocalDelivery { reg_id, invocation });
        if deliveries.is_closed() {
            return Err(SeatClosed);
        }
        Ok(())
    }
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
}

struct Seat {
    /// The enrolment the seat belongs to: no other withdraws it.
    owner: u64,
    session_id: SessionId,
    group: GroupName,
    ops: Vec<OpId>,
    deliveries: mpsc::Sender<LocalDelivery>,
}

/// A seat held by a Session: dropping it withdraws the seat, unless a later enrolment of the registration
/// replaced it.
pub struct Enrolment {
    seats: Arc<LocalSeats>,
    reg_id: RegId,
    owner: u64,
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
                deliveries,
            },
        );
        Enrolment {
            seats: Arc::clone(self),
            reg_id: terms.reg_id,
            owner,
        }
    }

    /// The seat of a registration of `group` that serves `op` and has room for one more delivery, the next in
    /// turn among those that do, with that room reserved. A seat that is full or whose Session stopped reading
    /// is passed over, so that no invocation is ever claimed for a seat that cannot take it.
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
        for reg_id in later.into_iter().chain(earlier) {
            let Some(seat) = state.seats.get(&reg_id) else {
                continue;
            };
            let session_id = seat.session_id.clone();
            if let Ok(slot) = seat.deliveries.clone().try_reserve_owned() {
                state.last_picked.insert(key, reg_id);
                return Some(ReservedSeat {
                    reg_id,
                    session_id,
                    slot,
                });
            }
        }
        None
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
