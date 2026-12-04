//! The use cases of the call lifecycle.

pub mod admission;
pub mod attachments;
pub mod attempt_lease;
pub mod call_authz;
pub mod call_deadline;
pub mod cancellation;
pub mod dispatch;
pub mod jitter;
pub mod node_clock;
pub mod node_lease;
pub mod policy_snapshot;
pub mod reapers;
pub mod responders;
pub mod sdk_support;
pub mod stop_grace;
pub mod subscriptions;
pub mod supported_semantics;
pub mod sweepers;

#[cfg(test)]
mod test_backend;
#[cfg(test)]
mod test_support;
