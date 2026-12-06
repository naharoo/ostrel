//! The registrations one Session holds, with the credits each has and the attempts its responder is running.

use std::collections::BTreeMap;
use std::num::NonZeroU32;

use ostrel_backend::types::{ClaimId, RegRenewal, SessionId};
use ostrel_proto::identifiers::{AttemptRef, RegId};

use super::settings::Capacity;

/// The registrations of one Session, each with the credits its responder granted and the attempts the node
/// claimed for it. A node keeps one of these per Session: credits are node-local, and this is the only place
/// that says how many a registration advertises, which `renew` reports and `members()` then returns.
#[derive(Debug, Default)]
pub struct SessionRegistrations {
    held: BTreeMap<RegId, HeldRegistration>,
    /// The attempts the Backend re-homed to this Session by a resume or a heartbeat, which no claim of its own
    /// booked.
    rebound: Vec<AttemptRef>,
}

#[derive(Debug)]
struct HeldRegistration {
    capacity: Capacity,
    credits: u32,
    /// The attempts the node claimed for the registration on this Session and has not seen end.
    in_flight: Vec<AttemptRef>,
    /// How many claims the Backend has answered, which numbers the next claim.
    claims: u32,
}

/// What a grant of credits did to a registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Granted {
    /// The credits the registration has now.
    pub credits: u32,
    /// How many of the granted credits the capacity left by the attempts in flight had no room for.
    pub refused: u32,
}

/// A Session frame named a registration its Session does not hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the Session holds no registration {reg_id}")]
pub struct UnknownRegistration {
    pub reg_id: RegId,
}

impl SessionRegistrations {
    /// How many registrations the Session holds, which `responders.max_registrations_per_session` caps.
    pub fn count(&self) -> usize {
        self.held.len()
    }

    pub fn holds(&self, reg_id: &RegId) -> bool {
        self.held.contains_key(reg_id)
    }

    /// Takes the registration into the Session with no credits, or gives one it already holds its new
    /// capacity, as a re-registration of the same `reg_id` does.
    pub fn hold(&mut self, reg_id: RegId, capacity: Capacity) {
        self.held
            .entry(reg_id)
            .and_modify(|held| held.capacity = capacity)
            .or_insert_with(|| HeldRegistration {
                capacity,
                credits: 0,
                in_flight: Vec::new(),
                claims: 0,
            });
    }

    pub fn release(&mut self, reg_id: &RegId) -> Result<(), UnknownRegistration> {
        self.held
            .remove(reg_id)
            .map(|_released| ())
            .ok_or(UnknownRegistration { reg_id: *reg_id })
    }

    /// Adds `credits` to the registration's, up to the capacity the attempts in flight leave free. A
    /// responder grants only what that capacity allows, so the refused part is a responder that over-granted.
    pub fn grant_more(
        &mut self,
        reg_id: &RegId,
        credits: u32,
    ) -> Result<Granted, UnknownRegistration> {
        let held = self.entry_mut(reg_id)?;
        let free = held.free();
        let wanted = held.credits.saturating_add(credits);
        held.credits = wanted.min(free);
        Ok(Granted {
            credits: held.credits,
            refused: wanted - held.credits,
        })
    }

    /// How many invocations the registration may claim now; none while it has no credits.
    pub fn claimable(&self, reg_id: &RegId) -> Result<Option<NonZeroU32>, UnknownRegistration> {
        Ok(NonZeroU32::new(self.entry(reg_id)?.credits))
    }

    /// The id of the registration's next claim. A claim the node repeats before the Backend answered one
    /// carries the same id, so the Backend replays it instead of claiming more invocations. The Session is
    /// in it because a resumed Session counts from zero again, and the Backend keeps a claim's id for a
    /// replay window that outlives the Session it was made on.
    pub fn claim_id(
        &self,
        session_id: &SessionId,
        reg_id: &RegId,
    ) -> Result<ClaimId, UnknownRegistration> {
        Ok(claim_id_of(session_id, reg_id, self.entry(reg_id)?.claims))
    }

    /// Books what a claim the Backend answered took: each attempt spends a credit and counts as in flight,
    /// and the registration's next claim takes a new claim id.
    pub fn claimed(
        &mut self,
        reg_id: &RegId,
        attempts: impl IntoIterator<Item = AttemptRef>,
    ) -> Result<(), UnknownRegistration> {
        let held = self.entry_mut(reg_id)?;
        held.claims = held.claims.wrapping_add(1);
        for attempt in attempts {
            held.credits = held.credits.saturating_sub(1);
            held.in_flight.push(attempt);
        }
        Ok(())
    }

    /// Whether the Session claimed or was re-homed the attempt and has not seen it end.
    pub fn holds_attempt(&self, attempt: &AttemptRef) -> bool {
        self.rebound.contains(attempt)
            || self
                .held
                .values()
                .any(|held| held.in_flight.contains(attempt))
    }

    /// Takes an attempt the Backend re-homed to the Session into the ones it holds, unless it already does.
    pub fn rebind(&mut self, attempt: &AttemptRef) {
        if !self.holds_attempt(attempt) {
            self.rebound.push(attempt.clone());
        }
    }

    /// Frees the capacity an ended attempt held, without returning its credit: a responder grants again as
    /// its handlers finish. Whether the Session was holding the attempt.
    pub fn ended(&mut self, attempt: &AttemptRef) -> bool {
        if let Some(index) = self.rebound.iter().position(|running| running == attempt) {
            self.rebound.remove(index);
            return true;
        }
        self.held
            .values_mut()
            .find_map(|held| {
                held.in_flight
                    .iter()
                    .position(|running| running == attempt)
                    .map(|index| held.in_flight.remove(index))
            })
            .is_some()
    }

    /// The credits every registration of the Session advertises, for one `renew`.
    pub fn renewals(&self) -> Vec<RegRenewal> {
        self.held
            .iter()
            .map(|(reg_id, held)| RegRenewal {
                reg_id: *reg_id,
                advertised_credits: held.credits,
            })
            .collect()
    }

    fn entry(&self, reg_id: &RegId) -> Result<&HeldRegistration, UnknownRegistration> {
        self.held
            .get(reg_id)
            .ok_or(UnknownRegistration { reg_id: *reg_id })
    }

    fn entry_mut(&mut self, reg_id: &RegId) -> Result<&mut HeldRegistration, UnknownRegistration> {
        self.held
            .get_mut(reg_id)
            .ok_or(UnknownRegistration { reg_id: *reg_id })
    }
}

/// A registration's claim id: its Session, its reg id and the number of claims the Backend has answered.
#[expect(
    clippy::expect_used,
    reason = "ids followed by a count are never the empty text, the one thing a claim id refuses"
)]
fn claim_id_of(session_id: &SessionId, reg_id: &RegId, claims: u32) -> ClaimId {
    ClaimId::try_from(format!("{session_id}/{reg_id}/{claims}"))
        .expect("a session id, a reg id and a count are never empty")
}

impl HeldRegistration {
    /// The capacity the attempts in flight leave free, which bounds the registration's credits.
    fn free(&self) -> u32 {
        let in_flight = u32::try_from(self.in_flight.len()).unwrap_or(u32::MAX);
        self.capacity.get().saturating_sub(in_flight)
    }
}

#[cfg(test)]
#[path = "credits_test.rs"]
mod credits_test;
