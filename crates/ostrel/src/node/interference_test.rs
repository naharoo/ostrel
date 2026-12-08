use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use futures_util::{FutureExt as _, StreamExt as _};
use ostrel_backend::types::{CallState, StreamDirection};
use ostrel_proto::identifiers::CallId;

use super::*;
use crate::node::interference::{self, Interference};

/// Interference is process-wide, so the tests that install one take turns.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

struct Scripted {
    drops_call_changed: AtomicBool,
    holds_dispatch: AtomicBool,
}

impl Scripted {
    fn new(drops_call_changed: bool, holds_dispatch: bool) -> Arc<Self> {
        Arc::new(Self {
            drops_call_changed: AtomicBool::new(drops_call_changed),
            holds_dispatch: AtomicBool::new(holds_dispatch),
        })
    }
}

impl Interference for Scripted {
    fn delivers(&self, event: &Event) -> bool {
        !(matches!(event, Event::CallChanged { .. })
            && self.drops_call_changed.load(Ordering::SeqCst))
    }

    fn holds(&self, method: &'static str) -> bool {
        method == "dispatch" && self.holds_dispatch.load(Ordering::SeqCst)
    }
}

fn changed(call_id: CallId) -> Event {
    Event::CallChanged {
        call_id,
        state: CallState::Completed,
    }
}

fn activity(call_id: CallId) -> Event {
    Event::StreamActivity {
        stream: StreamRef {
            call_id,
            direction: StreamDirection::Down,
        },
    }
}

#[tokio::test]
async fn a_notification_the_interference_drops_never_reaches_the_subscriber_and_the_next_one_does()
{
    let _turn = ONE_AT_A_TIME
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    interference::install(Scripted::new(true, false));
    let world = world().await;
    let call_id = CallId::generate();
    let mut events = world
        .metered
        .subscribe(&[Channel::Call(call_id)])
        .await
        .expect("the subscription opens");

    world
        .metered
        .notify(Channel::Call(call_id), changed(call_id))
        .await
        .expect("the notification is published");
    world
        .metered
        .notify(Channel::Call(call_id), activity(call_id))
        .await
        .expect("the marker is published");
    let next = events.next().await;
    interference::uninstall();

    assert_eq!(next, Some(activity(call_id)));
}

#[tokio::test]
async fn a_notification_the_interference_delivers_reaches_the_subscriber() {
    let _turn = ONE_AT_A_TIME
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    interference::install(Scripted::new(false, false));
    let world = world().await;
    let call_id = CallId::generate();
    let mut events = world
        .metered
        .subscribe(&[Channel::Call(call_id)])
        .await
        .expect("the subscription opens");

    world
        .metered
        .notify(Channel::Call(call_id), changed(call_id))
        .await
        .expect("the notification is published");
    let next = events.next().await;
    interference::uninstall();

    assert_eq!(next, Some(changed(call_id)));
}

#[tokio::test]
async fn with_no_interference_installed_every_notification_is_delivered() {
    let _turn = ONE_AT_A_TIME
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    interference::uninstall();
    let world = world().await;
    let call_id = CallId::generate();
    let mut events = world
        .metered
        .subscribe(&[Channel::Call(call_id)])
        .await
        .expect("the subscription opens");

    world
        .metered
        .notify(Channel::Call(call_id), changed(call_id))
        .await
        .expect("the notification is published");

    assert_eq!(events.next().await, Some(changed(call_id)));
}

#[tokio::test]
async fn a_dispatch_the_interference_holds_never_reaches_the_backend() {
    let _turn = ONE_AT_A_TIME
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let world = world().await;
    let call_id = admitted(&world).await;
    interference::install(Scripted::new(false, true));

    let held = world
        .metered
        .dispatch(&call_id, dispatch_spec(&world))
        .now_or_never();
    interference::uninstall();
    let record = world
        .metered
        .call(&call_id)
        .await
        .expect("the call is read")
        .expect("the call exists");

    assert!(held.is_none(), "the held dispatch answered");
    assert_eq!(record.state, CallState::Admitted);
}

#[tokio::test]
async fn a_dispatch_the_interference_does_not_hold_reaches_the_backend() {
    let _turn = ONE_AT_A_TIME
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let world = world().await;
    let call_id = admitted(&world).await;
    interference::install(Scripted::new(false, false));

    let answered = world
        .metered
        .dispatch(&call_id, dispatch_spec(&world))
        .await;
    interference::uninstall();

    assert!(answered.is_ok(), "{answered:?}");
}

fn dispatch_spec(world: &World) -> DispatchSpec {
    DispatchSpec {
        target: Target::Group {
            branch: Branch::Unicast,
            group: group(),
        },
        attempt: AttemptNumber::FIRST,
        queue_expires_at: later(world.backend_time(), Duration::from_secs(30)),
        avoid_session: None,
        collect: None,
    }
}
