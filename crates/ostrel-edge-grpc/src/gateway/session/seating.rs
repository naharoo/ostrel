//! The seats a Session takes in the node's hub: one for each registration it holds.

use std::collections::HashMap;
use std::sync::Arc;

use ostrel_core::local_seats::{Enrolment, LocalDelivery, LocalSeats, SeatTerms};
use ostrel_core::responders::{Registered, SessionId, SessionRegistrations};
use ostrel_proto::identifiers::RegId;
use tokio::sync::mpsc;

/// How many invocations the node may have claimed for a Session's seats that the Session has not yet read. A
/// seat with no room left is passed over by the node's dispatch, which then queues the call as it always did.
pub(crate) const LOCAL_DELIVERIES_PARKED: usize = 8;

/// The seats of one Session. Its registrations share one channel, so that the conversation reads one place for
/// everything the node claimed for it; a seat lives exactly as long as its registration is held and the Session
/// takes claims.
pub(crate) struct Seating {
    seats: Arc<LocalSeats>,
    session_id: SessionId,
    deliveries: mpsc::Sender<LocalDelivery>,
    parked: mpsc::Receiver<LocalDelivery>,
    enrolments: HashMap<RegId, Enrolment>,
}

impl Seating {
    pub(crate) fn new(seats: Arc<LocalSeats>, session_id: SessionId) -> Self {
        let (deliveries, parked) = mpsc::channel(LOCAL_DELIVERIES_PARKED);
        Self {
            seats,
            session_id,
            deliveries,
            parked,
            enrolments: HashMap::new(),
        }
    }

    /// Takes a seat for a registration the node accepted, in place of the one it held before, if any.
    pub(crate) fn enrol(&mut self, registered: &Registered) {
        let enrolment = self.seats.enrol(
            SeatTerms {
                reg_id: registered.reg_id,
                session_id: self.session_id.clone(),
                group: registered.group.clone(),
                ops: registered.ops.clone(),
            },
            self.deliveries.clone(),
        );
        self.enrolments.insert(registered.reg_id, enrolment);
    }

    /// Gives up the seat of a registration the responder gave up.
    pub(crate) fn give_up(&mut self, reg_id: &RegId) {
        self.enrolments.remove(reg_id);
    }

    /// Gives up the seat of every registration the Session no longer holds, as one whose lease the Backend lost.
    pub(crate) fn retain_held(&mut self, held: &SessionRegistrations) {
        self.enrolments.retain(|reg_id, _| held.holds(reg_id));
    }

    /// Gives up every seat, so that the node claims nothing more for the Session. What it already claimed is
    /// still read.
    pub(crate) fn withdraw_all(&mut self) {
        self.enrolments.clear();
    }

    /// The next invocation the node claimed for one of the Session's registrations. Never ready once the
    /// Session ends, which drops the channel with it.
    pub(crate) async fn next_delivery(&mut self) -> LocalDelivery {
        match self.parked.recv().await {
            Some(delivery) => delivery,
            None => std::future::pending().await,
        }
    }
}

#[cfg(test)]
#[path = "seating_test.rs"]
mod seating_test;
