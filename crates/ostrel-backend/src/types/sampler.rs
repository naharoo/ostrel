use ostrel_proto::identifiers::NodeId;

/// The answer to a request for the sampler lease: the one lease of the cluster that makes a node the only one to
/// sample the cluster-wide gauges.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SamplerLease {
    /// The requesting node holds the lease, newly taken or renewed.
    Held,
    /// A live lease belongs to another node.
    HeldBy(NodeId),
}
