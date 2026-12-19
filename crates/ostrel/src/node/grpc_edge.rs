//! How a gRPC Listener of this node is set up beyond what its configuration names.

use ostrel_config::ListenerConfig;
use ostrel_edge_grpc::gateway::user_streams::UserStreams;

/// The streams of the users of one gRPC Listener, each of which holds the listener's `max_streams_per_user`.
pub(super) fn user_streams(listener: &ListenerConfig) -> UserStreams {
    UserStreams::new(usize::try_from(listener.max_streams_per_user).unwrap_or(usize::MAX))
}

#[cfg(test)]
#[path = "grpc_edge_test.rs"]
mod grpc_edge_test;
