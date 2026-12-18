//! The registrations of the Sessions this node serves, as the node's dispatch sees them: a place a call may be
//! handed to without a queue and a claim race, which the Backend still decides (`dispatch_and_claim`).

use std::sync::{Arc, Mutex};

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
    state: Mutex<()>,
}

/// A seat held by a Session: dropping it withdraws the seat.
pub struct Enrolment {
    seats: Arc<LocalSeats>,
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
        let _ = (terms, deliveries, &self.state);
        Enrolment {
            seats: Arc::clone(self),
        }
    }

    /// The seat of a registration of `group` that serves `op`, the next in turn among those that do.
    pub fn pick(&self, op: &OpId, group: &GroupName) -> Option<PickedSeat> {
        let _ = (op, group);
        None
    }

    /// Hands a claimed invocation to the seat of `reg_id`.
    ///
    /// # Errors
    /// [`Undelivered`] when the seat is gone or its Session has not read the deliveries it holds.
    pub fn deliver(&self, delivery: LocalDelivery) -> Result<(), Undelivered> {
        let _ = delivery;
        Err(Undelivered::Gone)
    }
}

impl Drop for Enrolment {
    fn drop(&mut self) {
        let _ = &self.seats;
    }
}

#[cfg(test)]
#[path = "local_seats_test.rs"]
mod local_seats_test;
