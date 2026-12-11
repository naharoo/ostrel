//! How many invocations a responder lets a node send it: the capacity of its registration, and the credits
//! it grants against that capacity.

use std::num::NonZeroU32;

/// How many invocations a registration holds at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capacity(NonZeroU32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum CapacityError {
    #[error("a capacity of zero serves no invocation")]
    Zero,
}

impl Capacity {
    pub fn new(capacity: u32) -> Result<Self, CapacityError> {
        NonZeroU32::new(capacity)
            .map(Self)
            .ok_or(CapacityError::Zero)
    }

    pub fn get(self) -> u32 {
        self.0.get()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum CreditsError {
    #[error("the node sent an invocation the responder granted no credit for")]
    Unrequested,
}

/// The credits a node holds for one registration, as far as the responder can know them.
///
/// A credit is a promise to take one invocation, so the responder grants only what its capacity leaves free:
/// the credits the node still holds and the attempts in flight together never exceed it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Credits {
    capacity: Capacity,
    held_by_the_node: u32,
}

impl Credits {
    pub(crate) fn new(capacity: Capacity) -> Self {
        Self {
            capacity,
            held_by_the_node: 0,
        }
    }

    /// The credits to grant now, given the attempts in flight, which counts them as held by the node from
    /// here on.
    pub(crate) fn next_grant(&mut self, in_flight: u32) -> Option<NonZeroU32> {
        let free = self
            .capacity
            .get()
            .saturating_sub(in_flight)
            .saturating_sub(self.held_by_the_node);
        let grant = NonZeroU32::new(free)?;
        self.held_by_the_node += grant.get();
        Some(grant)
    }

    /// The node claimed an invocation, which uses one of its credits.
    pub(crate) fn invoked(&mut self) -> Result<(), CreditsError> {
        self.held_by_the_node = self
            .held_by_the_node
            .checked_sub(1)
            .ok_or(CreditsError::Unrequested)?;
        Ok(())
    }

    /// Credits are kept per node, so a node that takes over the registration holds none until it is granted
    /// some.
    pub(crate) fn new_session(&mut self) {
        self.held_by_the_node = 0;
    }
}

#[cfg(test)]
#[path = "credits_test.rs"]
mod credits_test;
