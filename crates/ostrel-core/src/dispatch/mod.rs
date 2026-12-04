//! The dispatch of a call.

pub mod dispatchable_call;
pub mod group_selection;
pub mod pre_claim;
pub mod queue_expiry;

#[cfg(test)]
#[path = "mod_test.rs"]
mod mod_test;
