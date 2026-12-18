//! How a gRPC Listener of this node is set up beyond what its configuration names.

use ostrel_edge_grpc::gateway::user_streams::UserStreams;

/// The most long streams (`Invoke` and `Attach`) one user may hold on a gRPC Listener of one node.
pub(super) const MAX_STREAMS_PER_USER: usize = 64;

/// The streams of the users of one gRPC Listener, each of which holds [`MAX_STREAMS_PER_USER`].
pub(super) fn user_streams() -> UserStreams {
    UserStreams::new(MAX_STREAMS_PER_USER)
}

#[cfg(test)]
#[path = "grpc_edge_test.rs"]
mod grpc_edge_test;
