//! A node follows a Backend's notifications only if the Backend publishes any: what the node's own wiring
//! asks of a Backend whose capabilities say `notifications: false`, seen through the subscriptions that reach it.

use std::sync::Arc;

use ostrel_backend::conformance::FaultyBackend;
use ostrel_backend::types::Capabilities;
use ostrel_backend::{Clock, ManualClock};
use ostrel_backend_memory::MemoryBackend;
use ostrel_core::dispatch::Dispatcher;
use ostrel_core::dispatch::group_selection::GroupDraw;
use ostrel_core::node_clock::NodeClock;
use ostrel_core::stop_notices::StopNotices;
use ostrel_values::{NodeId, Ts};

use super::drain::Switch;
use super::{follow_stop_notices, serve_waiters};
use crate::dev::settings::DevSettings;
use crate::test_support::with_capabilities::WithCapabilities;

const PUBLISHING: Capabilities = Capabilities {
    native_expiry: false,
    notifications: true,
    durable: false,
    multi_node: false,
    max_value_bytes: u64::MAX,
};

const PUBLISHING_NOTHING: Capabilities = Capabilities {
    notifications: false,
    ..PUBLISHING
};

struct World {
    backend: &'static FaultyBackend<WithCapabilities<MemoryBackend>>,
    clock: Arc<ManualClock>,
    synced: &'static NodeClock,
}

impl World {
    async fn on(capabilities: Capabilities) -> Self {
        let start = Ts::try_from(1_800_000_000_000_000).expect("an instant");
        let clock = Arc::new(ManualClock::new(start));
        let backend: &'static FaultyBackend<WithCapabilities<MemoryBackend>> =
            Box::leak(Box::new(FaultyBackend::new(WithCapabilities::new(
                MemoryBackend::new(Arc::clone(&clock) as Arc<dyn Clock>),
                capabilities,
            ))));
        let synced: &'static NodeClock = Box::leak(Box::new(
            NodeClock::sync(Arc::clone(&clock) as Arc<dyn Clock>, backend)
                .await
                .expect("the in-memory backend answers"),
        ));
        Self {
            backend,
            clock,
            synced,
        }
    }

    fn waiting(&self) -> Dispatcher<'static> {
        Dispatcher::new(
            self.backend,
            self.synced,
            NodeId::generate(),
            &DevSettings::built_in().config.housekeeping,
            GroupDraw::UNIFORM,
        )
    }

    /// Turns of the runtime a loop is given to reach its next sleep before the test says it never did.
    const TURNS: usize = 10_000;

    async fn until_asleep(&self) {
        for _ in 0..Self::TURNS {
            if self.clock.sleepers() > 0 {
                return;
            }
            tokio::task::yield_now().await;
        }
        panic!("the loop never went to sleep");
    }
}

#[tokio::test]
async fn the_stops_of_a_backend_that_publishes_nothing_are_not_subscribed_to_and_the_follower_ends() {
    let world = World::on(PUBLISHING_NOTHING).await;
    let subscriptions = world.backend.faults().hold_subscriptions();
    let switch = Switch::new();
    let stops = StopNotices::new();
    let settings = DevSettings::built_in();

    let followed = follow_stop_notices(
        world.backend,
        world.synced,
        NodeId::generate(),
        &stops,
        &settings.config,
        switch.stopper(),
    );
    tokio::select! {
        () = followed => {}
        () = subscriptions.until_calls(1) => panic!("the stops were subscribed to on a Backend that publishes nothing"),
    }

    assert_eq!(subscriptions.calls(), 0);
}

#[tokio::test]
async fn the_stops_of_a_backend_that_publishes_are_subscribed_to() {
    let world = World::on(PUBLISHING).await;
    let subscriptions = world.backend.faults().hold_subscriptions();
    let switch = Switch::new();
    let stops = StopNotices::new();
    let settings = DevSettings::built_in();

    let followed = follow_stop_notices(
        world.backend,
        world.synced,
        NodeId::generate(),
        &stops,
        &settings.config,
        switch.stopper(),
    );
    tokio::select! {
        () = followed => panic!("the follower ended on a Backend that publishes"),
        () = subscriptions.until_calls(1) => {}
    }

    assert_eq!(subscriptions.calls(), 1);
}

#[tokio::test]
async fn the_waiters_of_a_backend_that_publishes_nothing_never_subscribe_and_poll() {
    let world = World::on(PUBLISHING_NOTHING).await;
    let subscriptions = world.backend.faults().hold_subscriptions();
    let switch = Switch::new();

    let serving = serve_waiters(world.waiting(), world.backend, switch.signal());
    tokio::select! {
        () = serving => panic!("the waiters ended before they were stopped"),
        () = world.until_asleep() => {}
        () = subscriptions.until_calls(1) => panic!("the waiters subscribed on a Backend that publishes nothing"),
    }

    assert_eq!(subscriptions.calls(), 0);
}

#[tokio::test]
async fn the_waiters_of_a_backend_that_publishes_subscribe_to_membership() {
    let world = World::on(PUBLISHING).await;
    let subscriptions = world.backend.faults().hold_subscriptions();
    let switch = Switch::new();

    let serving = serve_waiters(world.waiting(), world.backend, switch.signal());
    tokio::select! {
        () = serving => panic!("the waiters ended before they were stopped"),
        () = subscriptions.until_calls(1) => {}
    }

    assert_eq!(subscriptions.calls(), 1);
}
