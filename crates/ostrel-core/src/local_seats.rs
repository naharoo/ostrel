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

/// The seat dispatch chose: the registration and the Session the claim is made for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickedSeat {
    pub reg_id: RegId,
    pub session_id: SessionId,
}

/// Why an invocation could not be handed to a seat. The attempt it belongs to is leased, so the lease lapsing
/// redelivers it as for any claimed invocation that is never delivered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Undelivered {
    #[error("the seat was withdrawn or its Session no longer reads its deliveries")]
    Gone,
    #[error("the Session has not yet read the deliveries it holds")]
    Full,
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

    /// The seat of a registration of `group` that serves `op`, the next in turn among those that do.
    pub fn pick(&self, op: &OpId, group: &GroupName) -> Option<PickedSeat> {
        let mut state = self.state();
        let key = (op.clone(), group.clone());
        let serving: Vec<RegId> = state
            .seats
            .iter()
            .filter(|(_, seat)| seat.group == *group && seat.ops.contains(op))
            .map(|(reg_id, _)| *reg_id)
            .collect();
        let after = state.last_picked.get(&key).copied();
        let next = serving
            .iter()
            .copied()
            .find(|reg_id| after.is_none_or(|last| *reg_id > last))
            .or_else(|| serving.first().copied())?;
        state.last_picked.insert(key, next);
        let session_id = state.seats.get(&next)?.session_id.clone();
        Some(PickedSeat {
            reg_id: next,
            session_id,
        })
    }

    /// Hands a claimed invocation to the seat of its registration.
    ///
    /// # Errors
    /// [`Undelivered`] when the seat is gone or its Session has not read the deliveries it holds.
    pub fn deliver(&self, delivery: LocalDelivery) -> Result<(), Undelivered> {
        let deliveries = self
            .state()
            .seats
            .get(&delivery.reg_id)
            .map(|seat| seat.deliveries.clone())
            .ok_or(Undelivered::Gone)?;
        deliveries
            .try_send(delivery)
            .map_err(|refused| match refused {
                mpsc::error::TrySendError::Full(_held) => Undelivered::Full,
                mpsc::error::TrySendError::Closed(_gone) => Undelivered::Gone,
            })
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
