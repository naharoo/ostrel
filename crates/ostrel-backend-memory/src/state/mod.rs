//! The in-memory Backend's state, one part per concern, so each family of Backend methods extends only its own.

mod admission;
mod attempt_progress;
mod audit;
mod call_deadline;
mod call_effects;
mod call_snapshot;
mod calls;
mod cancellation;
mod claim;
mod claim_replays;
mod completion;
mod contracts;
mod crypto;
mod dispatch;
mod expiry;
mod layout;
mod membership;
mod nodes;
mod notifications;
mod outcomes;
mod queues;
mod resolution;
mod stored_call;
mod streams;
mod sweep;
#[cfg(test)]
pub(crate) mod test_support;
mod time;

use audit::AuditState;
use calls::CallsState;
use claim_replays::ClaimReplaysState;
use contracts::ContractsState;
use crypto::CryptoState;
use expiry::ExpiryState;
pub(crate) use expiry::node_lease;
use layout::LayoutState;
use membership::MembershipState;
use nodes::NodesState;
use notifications::NotificationsState;
use queues::QueuesState;
use streams::StreamsState;
pub(crate) use time::{TimeState, expires_at};

/// Everything the in-memory Backend holds. Each Backend method is one atomic transition because it runs
/// entirely while holding the lock around this state.
#[derive(Debug, Default)]
#[expect(
    dead_code,
    reason = "each concern's part is read by the Backend methods that own it, which are not implemented yet"
)]
pub(crate) struct State {
    pub(crate) time: TimeState,
    pub(crate) layout: LayoutState,
    pub(crate) contracts: ContractsState,
    pub(crate) nodes: NodesState,
    pub(crate) membership: MembershipState,
    pub(crate) calls: CallsState,
    pub(crate) queues: QueuesState,
    pub(crate) claim_replays: ClaimReplaysState,
    pub(crate) streams: StreamsState,
    pub(crate) expiry: ExpiryState,
    pub(crate) notifications: NotificationsState,
    pub(crate) crypto: CryptoState,
    pub(crate) audit: AuditState,
}
