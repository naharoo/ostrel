//! The waits the gateway's streams are handed, made on the node's clock.

use ostrel_core::armed_waits::{
    ATTACHMENT_POLL_LABEL, KEEPALIVE_LABEL, SESSION_CLAIM_LABEL, announced,
};
use ostrel_core::node_clock::{NodeClock, wait_on};
use ostrel_edge_grpc::gateway::waits::{Wait, Waits};

/// One wait per loop of the gateway, each announced under its own label so that a scenario can order a move of
/// a manual clock on the loop being asleep.
pub fn edge_waits(clock: &'static NodeClock) -> Waits {
    Waits {
        keepalive: on_the_clock(clock, KEEPALIVE_LABEL),
        claim: on_the_clock(clock, SESSION_CLAIM_LABEL),
        attachment_poll: on_the_clock(clock, ATTACHMENT_POLL_LABEL),
    }
}

fn on_the_clock(clock: &'static NodeClock, label: &'static str) -> Wait {
    Wait::new(move |after| {
        Box::pin(async move { announced(&label, wait_on(clock.local(), after)).await })
    })
}

#[cfg(test)]
#[path = "edge_waits_test.rs"]
mod edge_waits_test;
