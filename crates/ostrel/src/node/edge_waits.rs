//! The waits the gateway's streams are handed, made on the node's clock.

use std::sync::Arc;

use ostrel_backend::{Clock, instant_after};
use ostrel_core::armed_waits::{
    ATTACHMENT_POLL_LABEL, CALL_WATCH_LABEL, Instance, KEEPALIVE_LABEL, SESSION_CLAIM_LABEL,
    instance, instance_label,
};
use ostrel_core::node_clock::NodeClock;
use ostrel_edge_grpc::gateway::waits::{Wait, Waits};
use ostrel_proto::identifiers::Ts;

/// One wait per loop of the gateway. Each loop instance (a call stream, a Session) asks its wait for one of its
/// own, announced under the label of the loop and the id of the instance so that a scenario can order a move of a
/// manual clock on that instance being asleep.
pub fn edge_waits(clock: &'static NodeClock) -> Waits {
    edge_waits_on(clock, true)
}

/// The waits of `edge_waits`, whose instances are named only where `announcing`.
pub(super) fn edge_waits_on(clock: &'static NodeClock, _announcing: bool) -> Waits {
    Waits {
        keepalive: of_instances(clock, KEEPALIVE_LABEL),
        claim: of_instances(clock, SESSION_CLAIM_LABEL),
        attachment_poll: of_instances(clock, ATTACHMENT_POLL_LABEL),
        call_watch: Some(of_instances(clock, CALL_WATCH_LABEL)),
    }
}

fn of_instances(clock: &'static NodeClock, kind: &'static str) -> Wait {
    on_the_clock(clock, None).with_instances(move |id| {
        on_the_clock(clock, Some(Arc::new(instance(&instance_label(kind, &id)))))
    })
}

/// A wait on the node's clock. The instant it ends at is read when the sleep is made, so that a loop that makes
/// its next sleep before it handles what woke it waits for the interval from the wake.
fn on_the_clock(clock: &'static NodeClock, announcing: Option<Arc<Instance>>) -> Wait {
    Wait::new(move |after| {
        let until = instant_after(clock.local().now(), after);
        let announcing = announcing.clone();
        Box::pin(async move {
            let wait = sleep_until(clock.local(), until);
            match &announcing {
                Some(announcing) => {
                    announcing.announced(wait).await;
                }
                None => wait.await,
            }
        })
    })
}

async fn sleep_until(clock: &dyn Clock, until: Option<Ts>) {
    match until {
        Some(until) => clock.sleep_until(until).await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
#[path = "edge_waits_test.rs"]
mod edge_waits_test;
