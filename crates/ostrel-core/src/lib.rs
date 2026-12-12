//! The use cases of the call lifecycle.

pub mod admission;
pub mod armed_waits;
pub mod attachments;
pub mod attempt_end;
pub mod attempt_lease;
pub mod attempt_timeout;
pub mod call_authz;
pub mod call_deadline;
pub mod call_log;
pub mod cancellation;
pub mod capabilities;
pub mod dispatch;
pub mod jitter;
pub mod metrics;
pub mod node_clock;
pub mod node_lease;
pub mod observation;
pub mod policy_snapshot;
pub mod progress_timeout;
pub mod quotas;
pub mod reapers;
pub mod responders;
pub mod retry_decision;
pub mod sdk_support;
pub mod span_id_draw;
pub mod stop_grace;
pub mod stop_notices;
pub mod stream_end;
pub mod stream_items;
pub mod stream_reader;
pub mod stream_writer;
pub mod subscriptions;
pub mod supported_semantics;
pub mod sweepers;
pub mod trace_context;

#[cfg(test)]
mod test_backend;
#[cfg(test)]
mod test_support;
