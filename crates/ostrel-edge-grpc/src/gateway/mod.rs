//! The Gateway service as callers use it: `Invoke`, `Attach`, `Cancel` and `GetCall`.

mod accepted_call;
mod attach;
mod invoke;

pub mod authentication;
pub mod call_status;
pub mod drain;
pub mod frame_stream;
pub mod frames;
pub mod status;
pub mod use_cases;

#[cfg(test)]
mod test_support;

#[cfg(test)]
#[path = "mod_test.rs"]
mod mod_test;

use std::time::Duration;

use ostrel_proto::identifiers::NodeId;

use self::authentication::CallerAuthentication;
use self::drain::DrainSignal;
use self::use_cases::CallUseCases;

/// What one gRPC Listener serves the Gateway service with. The composition root binds each use case to
/// `ostrel-core`, which owns every rule a call passes.
#[derive(Clone)]
pub struct GatewayService {
    pub calls: CallUseCases,
    pub authentication: CallerAuthentication,
    pub drain: DrainSignal,
    /// The node that admits the calls of this Listener.
    pub node_id: NodeId,
    /// How often an open call stream carries a `Keepalive`
    /// (`housekeeping.invoke_keepalive_interval`), so that an SDK behind a proxy that answers the
    /// connection's own pings still notices a node that stopped answering.
    pub keepalive_interval: Duration,
}
