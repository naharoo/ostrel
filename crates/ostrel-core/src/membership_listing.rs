//! The types of a membership listing, as the control plane asks for one and reads the answer.

use ostrel_gateway_proto::identifiers::Ts;

use crate::audit::Paged;

pub use ostrel_backend::types::{
    GroupInfo, NodeCounts, NodeInfo, RegFilter, Registration, RegistrationInfo,
};

/// A page of the nodes the Backend lists, with the Backend time they were listed at: a node's health is
/// whether its lease has not ended at that time.
#[derive(Debug, Clone, PartialEq)]
pub struct NodesAt {
    pub at: Ts,
    pub nodes: Paged<NodeInfo>,
}
