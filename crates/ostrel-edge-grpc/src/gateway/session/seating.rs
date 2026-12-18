//! The seats a Session takes in the node's hub: one for each registration it holds.

/// How many invocations the node may have claimed for a Session's seats that the Session has not yet read.
pub(crate) const LOCAL_DELIVERIES_PARKED: usize = 8;

#[cfg(test)]
#[path = "seating_test.rs"]
mod seating_test;
