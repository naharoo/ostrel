//! The values the server crates share and the published protocol does not carry: Backend time, the identifiers of
//! a node and of a wrapped DEK, and the bounds of the fields a call's frame carries. They live here, not in
//! `ostrel-gateway-proto`, so that nothing a caller or a responder never sees becomes part of a published API.

mod deletion_lease;
pub mod frame_bounds;
mod ids;
mod ts;

pub use deletion_lease::{
    DELETION_OPS_BUDGET, MAX_CLOSURE_LEASE, SCAN_PAGES_PER_OP, deletion_lease,
};
pub use ids::{DekId, DekKind, NodeId, NodeKind};
pub use ts::{Ts, TsError};
