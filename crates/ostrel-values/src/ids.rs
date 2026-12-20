use ostrel_gateway_proto::identifiers::PrefixedId;
use ostrel_gateway_proto::identifiers::{IdKind, sealed};

/// The kind of [`NodeId`].
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub enum NodeKind {}

impl sealed::Sealed for NodeKind {}

impl IdKind for NodeKind {
    const PREFIX: &'static str = "n_";
    const TYPE_NAME: &'static str = "NodeId";
}

/// Identifies a node: `n_` + UUID version 7, generated at startup.
pub type NodeId = PrefixedId<NodeKind>;

/// The kind of [`DekId`].
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub enum DekKind {}

impl sealed::Sealed for DekKind {}

impl IdKind for DekKind {
    const PREFIX: &'static str = "d_";
    const TYPE_NAME: &'static str = "DekId";
}

/// Identifies a wrapped DEK in the Backend: `d_` + UUID version 7.
pub type DekId = PrefixedId<DekKind>;

#[cfg(test)]
#[path = "ids_test.rs"]
mod ids_test;
