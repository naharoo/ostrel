//! The use cases of the call lifecycle.

pub mod admission;
pub mod dispatch;
pub mod node_clock;
pub mod policy_snapshot;
pub mod responders;
pub mod supported_semantics;

#[cfg(test)]
mod test_backend;
#[cfg(test)]
mod test_support;
