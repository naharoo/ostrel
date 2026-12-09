use std::sync::{Arc, Mutex};

use futures_util::{FutureExt as _, StreamExt as _};
use ostrel_backend::types::{
    CallState, Channel, DispatchSpec, Event, StreamDirection, StreamRef, Target,
};
use std::time::Duration;

use ostrel_backend::types::{ClaimId, ExpiryKind};
use ostrel_backend::{Backend, BackendError, ManualClock};
use ostrel_backend_memory::MemoryBackend;
use ostrel_proto::identifiers::{AttemptNumber, Branch, CallId, GroupName, Ts};

use super::*;

/// What a test tells the decorator: which notification kinds it drops and which methods it holds, and which
/// methods it was asked about.
#[derive(Default)]
struct Scripted {
    drops_call_changed: bool,
    holds_everything: bool,
    asked_to_hold: Mutex<Vec<&'static str>>,
}

impl Interference for Scripted {
    fn delivers(&self, event: &Event) -> bool {
        !(self.drops_call_changed && matches!(event, Event::CallChanged { .. }))
    }

    fn holds(&self, method: &'static str) -> bool {
        self.asked_to_hold
            .lock()
            .expect("the list is not poisoned")
            .push(method);
        self.holds_everything
    }
}

fn memory() -> MemoryBackend {
    MemoryBackend::new(Arc::new(ManualClock::new(
        Ts::try_from(1_700_000_000_000_000_i64).expect("a time"),
    )))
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

fn dispatch_spec() -> DispatchSpec {
    DispatchSpec {
        target: Target::Group {
            span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
            branch: Branch::Unicast,
            group: GroupName::try_from("payments").expect("a group name"),
        },
        attempt: AttemptNumber::FIRST,
        queue_expires_at: Ts::try_from(1_700_000_030_000_000_i64).expect("a time"),
        avoid_session: None,
        collect: None,
    }
}

#[tokio::test]
async fn a_notification_of_a_dropped_kind_never_reaches_the_subscriber_and_the_next_one_does() {
    let backend = ChaosBackend::new(
        Box::new(memory()),
        Arc::new(Scripted {
            drops_call_changed: true,
            ..Scripted::default()
        }),
    );
    let call_id = CallId::generate();
    let mut events = backend
        .subscribe(&[Channel::Call(call_id)])
        .await
        .expect("the subscription opens");

    backend
        .notify(Channel::Call(call_id), changed(call_id))
        .await
        .expect("the notification is published");
    backend
        .notify(Channel::Call(call_id), activity(call_id))
        .await
        .expect("the marker is published");

    assert_eq!(events.next().await, Some(activity(call_id)));
}

#[tokio::test]
async fn a_notification_of_a_kind_that_is_not_dropped_reaches_the_subscriber() {
    let backend = ChaosBackend::new(Box::new(memory()), Arc::new(Scripted::default()));
    let call_id = CallId::generate();
    let mut events = backend
        .subscribe(&[Channel::Call(call_id)])
        .await
        .expect("the subscription opens");

    backend
        .notify(Channel::Call(call_id), changed(call_id))
        .await
        .expect("the notification is published");

    assert_eq!(events.next().await, Some(changed(call_id)));
}

#[tokio::test]
async fn a_dispatch_the_interference_holds_never_answers() {
    let backend = ChaosBackend::new(
        Box::new(memory()),
        Arc::new(Scripted {
            holds_everything: true,
            ..Scripted::default()
        }),
    );

    let held = backend
        .dispatch(&CallId::generate(), dispatch_spec())
        .now_or_never();

    assert!(held.is_none(), "the held dispatch answered");
}

#[tokio::test]
async fn a_dispatch_the_interference_does_not_hold_answers_as_the_backend_does() {
    let call_id = CallId::generate();
    let bare = memory().dispatch(&call_id, dispatch_spec()).await;
    let backend = ChaosBackend::new(Box::new(memory()), Arc::new(Scripted::default()));

    let answered = backend
        .dispatch(&call_id, dispatch_spec())
        .now_or_never()
        .expect("the dispatch answered at once");

    assert!(answered.is_ok(), "{answered:?}");
    assert_eq!(format!("{answered:?}"), format!("{bare:?}"));
}

#[tokio::test]
async fn only_a_dispatch_and_a_reaper_claim_are_ever_asked_about_so_every_other_call_goes_through_whatever_is_held()
 {
    let scripted = Arc::new(Scripted {
        holds_everything: true,
        ..Scripted::default()
    });
    let backend = ChaosBackend::new(
        Box::new(memory()),
        Arc::clone(&scripted) as Arc<dyn Interference>,
    );

    let now = backend.now().now_or_never().expect("now answered at once");
    let layout = backend
        .layout_version()
        .now_or_never()
        .expect("layout_version answered at once");

    assert!(now.is_ok(), "{now:?}");
    assert!(layout.is_ok(), "{layout:?}");
    assert!(
        scripted
            .asked_to_hold
            .lock()
            .expect("the list is not poisoned")
            .is_empty()
    );
}

fn claim_id() -> ClaimId {
    ClaimId::try_from("reaper-claim").expect("a claim id")
}

const CLAIM_HOLD: Duration = Duration::from_secs(30);

#[tokio::test]
async fn a_reaper_claim_the_interference_holds_is_applied_and_its_answer_is_lost() {
    let scripted = Arc::new(Scripted {
        holds_everything: true,
        ..Scripted::default()
    });
    let backend = ChaosBackend::new(
        Box::new(memory()),
        Arc::clone(&scripted) as Arc<dyn Interference>,
    );

    let held = backend
        .claim_expired_repeatable(claim_id(), ExpiryKind::AttemptLease, 8, CLAIM_HOLD)
        .now_or_never()
        .expect("the held claim answered at once, as a lost answer does");

    assert!(
        matches!(held, Err(BackendError::Ambiguous { .. })),
        "{held:?}"
    );
    assert_eq!(
        scripted
            .asked_to_hold
            .lock()
            .expect("the list is not poisoned")
            .as_slice(),
        ["claim_expired_repeatable"]
    );
    let repeated_with_another_batch = backend
        .inner
        .claim_expired_repeatable(claim_id(), ExpiryKind::AttemptLease, 9, CLAIM_HOLD)
        .await;
    assert!(
        matches!(
            repeated_with_another_batch,
            Err(BackendError::Invalid { .. })
        ),
        "the Backend applied the held claim, so its id is taken: {repeated_with_another_batch:?}"
    );
}

#[tokio::test]
async fn a_reaper_claim_the_interference_does_not_hold_answers_as_the_backend_does() {
    let backend = ChaosBackend::new(Box::new(memory()), Arc::new(Scripted::default()));

    let answered = backend
        .claim_expired_repeatable(claim_id(), ExpiryKind::AttemptLease, 8, CLAIM_HOLD)
        .now_or_never()
        .expect("the claim answered at once");

    assert!(
        matches!(&answered, Ok(claimed) if claimed.is_empty()),
        "{answered:?}"
    );
}

#[test]
fn a_chaos_backend_reports_the_capabilities_of_the_backend_it_wraps() {
    let backend = ChaosBackend::new(Box::new(memory()), Arc::new(Scripted::default()));

    assert_eq!(
        format!("{:?}", backend.capabilities()),
        format!("{:?}", memory().capabilities())
    );
}
