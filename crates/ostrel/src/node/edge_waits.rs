//! The waits the gateway's streams are handed, made on the node's clock.

use std::sync::Arc;

use ostrel_backend::{Clock, instant_after};
use ostrel_core::armed_waits::{
    ANNOUNCES_INSTANCES, ATTACHMENT_POLL_LABEL, BODY_READ_LABEL, CALL_WATCH_LABEL, HTTP_HOLD_LABEL,
    HTTP_KEEPALIVE_LABEL, HTTP_POLL_LABEL, Instance, KEEPALIVE_LABEL, SESSION_CLAIM_LABEL,
    SESSION_HEARTBEAT_DEADLINE_LABEL, STREAM_POLL_LABEL, announced, instance, instance_label,
};
use ostrel_core::node_clock::NodeClock;
use ostrel_core::waits::{Wait, Waits};
use ostrel_edge_http::http_calls::HttpWaits;
use ostrel_proto::identifiers::Ts;

/// One wait per loop of the gateway. Each loop instance (a call stream, a Session) asks its wait for one of its
/// own, announced under the label of the loop and the id of the instance so that a scenario can order a move of a
/// manual clock on that instance being asleep.
pub fn edge_waits(clock: &'static NodeClock) -> Waits {
    edge_waits_on(clock, ANNOUNCES_INSTANCES)
}

/// The waits of the HTTP edge's call answers, on the node's clock. Each request that waits asks its wait for one
/// of its own, announced under the label of the wait and the id of its call, as the loops of the gateway are.
pub fn http_waits(clock: &'static NodeClock) -> HttpWaits {
    http_waits_on(clock, ANNOUNCES_INSTANCES)
}

/// What a request body waits for its time on: the node's clock, one wait for every request, announced as the one
/// loop `BODY_READ_LABEL` because no scenario has to tell the bodies apart.
pub(super) fn body_read_wait(clock: &'static NodeClock) -> Wait {
    Wait::new(move |after| {
        let until = instant_after(clock.local().now(), after);
        Box::pin(announced(
            &BODY_READ_LABEL,
            sleep_until(clock.local(), until),
        ))
    })
}

/// The waits of `http_waits`, whose instances are named only where `announcing`.
pub(super) fn http_waits_on(clock: &'static NodeClock, announcing: bool) -> HttpWaits {
    let of = |kind: &'static str| {
        if announcing {
            of_instances(clock, kind)
        } else {
            on_the_clock(clock, None)
        }
    };
    HttpWaits {
        poll: of(HTTP_POLL_LABEL),
        hold: of(HTTP_HOLD_LABEL),
        keepalive: of(HTTP_KEEPALIVE_LABEL),
        call_watch: announcing.then(|| of_instances(clock, CALL_WATCH_LABEL)),
    }
}

/// The waits of `edge_waits`, whose instances are named, and whose open watches are marked, only where
/// `announcing`: a node that announces nothing gives each loop one wait that its instances share, so that no
/// instance makes a label or an entry for nothing.
pub(super) fn edge_waits_on(clock: &'static NodeClock, announcing: bool) -> Waits {
    let of = |kind: &'static str| {
        if announcing {
            of_instances(clock, kind)
        } else {
            on_the_clock(clock, None)
        }
    };
    Waits {
        keepalive: of(KEEPALIVE_LABEL),
        claim: of(SESSION_CLAIM_LABEL),
        heartbeat_deadline: of(SESSION_HEARTBEAT_DEADLINE_LABEL),
        attachment_poll: of(ATTACHMENT_POLL_LABEL),
        stream_poll: of(STREAM_POLL_LABEL),
        call_watch: announcing.then(|| of_instances(clock, CALL_WATCH_LABEL)),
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
