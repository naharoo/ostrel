//! The in-memory Backend's state, one part per concern, so each family of Backend methods extends only its own.

mod admission;
mod admission_fences;
mod attempt_progress;
mod audit;
mod call_deadline;
mod call_effects;
mod call_snapshot;
mod calls;
mod cancellation;
mod claim;
mod claim_anchors;
mod claim_continuation;
mod claim_replays;
mod completion;
mod contract_deletion;
mod contracts;
mod dedup;
mod deks;
mod dispatch;
mod dispatch_claim;
mod expiry;
mod group_locks;
mod group_places;
mod layout;
mod membership;
mod nodes;
mod notifications;
mod op_closures;
mod outcomes;
mod queues;
mod quotas;
mod reservations;
mod resolution;
mod sampler;
mod stored;
mod stored_broadcast;
mod stored_call;
mod streams;
mod sweep;
#[cfg(test)]
pub(crate) mod test_support;
mod time;
mod waiting;

use admission_fences::AdmissionFencesState;
use audit::AuditState;
use calls::CallsState;
use claim_anchors::ClaimAnchorsState;
use claim_replays::ClaimReplaysState;
pub(crate) use contract_deletion::ClosedDeletion;
use contracts::ContractsState;
use dedup::DedupState;
pub(crate) use dedup::RecordKey;
use deks::DeksState;
use expiry::ExpiryState;
pub(crate) use expiry::{ClaimIdReused, node_lease};
use group_locks::GroupLocksState;
use group_places::GroupPlacesState;
use layout::LayoutState;
use membership::MembershipState;
use nodes::NodesState;
use notifications::NotificationsState;
use op_closures::OpClosuresState;
use queues::QueuesState;
use quotas::QuotasState;
use reservations::ReservationsState;
use sampler::SamplerState;
use streams::StreamsState;
pub(crate) use time::{TimeState, expires_at};

/// Everything the in-memory Backend holds. Each Backend method is one atomic transition because it runs
/// entirely while holding the lock around this state.
#[derive(Debug, Default)]
pub(crate) struct State {
    pub(crate) time: TimeState,
    pub(crate) layout: LayoutState,
    pub(crate) contracts: ContractsState,
    pub(crate) nodes: NodesState,
    pub(crate) sampler: SamplerState,
    pub(crate) membership: MembershipState,
    pub(crate) calls: CallsState,
    pub(crate) dedup: DedupState,
    pub(crate) quotas: QuotasState,
    pub(crate) reservations: ReservationsState,
    pub(crate) fences: AdmissionFencesState,
    pub(crate) queues: QueuesState,
    pub(crate) places: GroupPlacesState,
    pub(crate) group_locks: GroupLocksState,
    pub(crate) claim_replays: ClaimReplaysState,
    pub(crate) claim_anchors: ClaimAnchorsState,
    pub(crate) op_closures: OpClosuresState,
    pub(crate) expiry: ExpiryState,
    pub(crate) notifications: NotificationsState,
    pub(crate) streams: StreamsState,
    pub(crate) audit: AuditState,
    pub(crate) deks: DeksState,
}
