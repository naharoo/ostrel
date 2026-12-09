use std::sync::{Arc, Mutex};

use futures_util::{FutureExt as _, StreamExt as _};
use ostrel_backend::types::{
    CallState, Channel, DispatchSpec, Event, StreamDirection, StreamRef, Target,
};
use std::time::Duration;

use ostrel_backend::types::{ClaimId, ExpiryKind, NodeInfo};
use ostrel_backend::{Backend, BackendError, ManualClock};
use ostrel_backend_memory::MemoryBackend;
use ostrel_proto::identifiers::{AttemptNumber, Branch, CallId, GroupName, NodeId, Ts};

use super::*;

/// What a test tells the decorator: which notification kinds it drops and which methods it holds, and which
/// methods it was asked about.
#[derive(Default)]
struct Scripted {
    drops_call_changed: bool,
    holds_everything: bool,
    asked_to_hold: Mutex<Vec<&'static str>>,
    /// The kind whose claims the gate holds while it stands.
    gated_claims: Mutex<Option<ExpiryKind>>,
    lost_claims: Mutex<Vec<(ExpiryKind, usize)>>,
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

    fn holds_claims(&self, kind: ExpiryKind) -> bool {
        *self.gated_claims.lock().expect("not poisoned") == Some(kind)
    }

    fn lost_claim(&self, kind: ExpiryKind, entries: usize) {
        self.lost_claims
            .lock()
            .expect("not poisoned")
            .push((kind, entries));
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

const LEASE: Duration = Duration::from_secs(15);

/// A Backend with one node whose lease is due, so that a claim of `NodeLease` returns one entry.
async fn with_a_due_node_lease() -> MemoryBackend {
    let clock = Arc::new(ManualClock::new(
        Ts::try_from(1_700_000_000_000_000_i64).expect("a time"),
    ));
    let backend = MemoryBackend::new(clock.clone() as Arc<dyn ostrel_backend::Clock>);
    let node = NodeInfo {
        node_id: NodeId::generate(),
        version: "1.0.0".to_owned(),
        started_at: Ts::try_from(1_700_000_000_000_000_i64).expect("a time"),
    };
    backend
        .node_heartbeat(&node, LEASE)
        .await
        .expect("the node heartbeats");
    clock.advance(LEASE).expect("the clock moves");
    backend
}

fn gate_on(kind: ExpiryKind) -> Arc<Scripted> {
    Arc::new(Scripted {
        gated_claims: Mutex::new(Some(kind)),
        ..Scripted::default()
    })
}

#[tokio::test]
async fn the_first_claim_of_an_id_that_returns_entries_is_applied_and_its_answer_lost_under_the_gate()
 {
    let scripted = gate_on(ExpiryKind::NodeLease);
    let backend = ChaosBackend::new(
        Box::new(with_a_due_node_lease().await),
        Arc::clone(&scripted) as Arc<dyn Interference>,
    );

    let held = backend
        .claim_expired_repeatable(claim_id(), ExpiryKind::NodeLease, 8, CLAIM_HOLD)
        .await;

    assert!(
        matches!(held, Err(BackendError::Ambiguous { .. })),
        "{held:?}"
    );
    assert_eq!(
        scripted
            .lost_claims
            .lock()
            .expect("not poisoned")
            .as_slice(),
        [(ExpiryKind::NodeLease, 1)]
    );
    let repeated_with_another_batch = backend
        .inner
        .claim_expired_repeatable(claim_id(), ExpiryKind::NodeLease, 9, CLAIM_HOLD)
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
async fn the_repeat_of_a_claim_whose_answer_was_lost_never_reaches_the_backend_while_the_gate_stands()
 {
    let scripted = gate_on(ExpiryKind::NodeLease);
    let backend = ChaosBackend::new(
        Box::new(with_a_due_node_lease().await),
        Arc::clone(&scripted) as Arc<dyn Interference>,
    );
    backend
        .claim_expired_repeatable(claim_id(), ExpiryKind::NodeLease, 8, CLAIM_HOLD)
        .await
        .unwrap_err();

    let repeated_with_another_batch = backend
        .claim_expired_repeatable(claim_id(), ExpiryKind::NodeLease, 9, CLAIM_HOLD)
        .await;

    assert!(
        matches!(
            repeated_with_another_batch,
            Err(BackendError::NotExecuted { .. })
        ),
        "a repeat the Backend never received, not the Backend's refusal of a reused id: {repeated_with_another_batch:?}"
    );
    assert_eq!(
        scripted.lost_claims.lock().expect("not poisoned").len(),
        1,
        "a held back repeat is not another lost claim"
    );
}

#[tokio::test]
async fn the_repeat_of_a_claim_whose_answer_was_lost_is_answered_by_the_backend_once_the_gate_opens()
 {
    let scripted = gate_on(ExpiryKind::NodeLease);
    let backend = ChaosBackend::new(
        Box::new(with_a_due_node_lease().await),
        Arc::clone(&scripted) as Arc<dyn Interference>,
    );
    backend
        .claim_expired_repeatable(claim_id(), ExpiryKind::NodeLease, 8, CLAIM_HOLD)
        .await
        .unwrap_err();
    *scripted.gated_claims.lock().expect("not poisoned") = None;

    let repeated = backend
        .claim_expired_repeatable(claim_id(), ExpiryKind::NodeLease, 8, CLAIM_HOLD)
        .await
        .expect("the gate is open");

    assert_eq!(repeated.len(), 1, "the entry the lost answer carried");
}

#[tokio::test]
async fn a_claim_that_returns_nothing_or_is_of_another_kind_is_answered_as_the_backend_does() {
    let scripted = gate_on(ExpiryKind::NodeLease);
    let backend = ChaosBackend::new(
        Box::new(with_a_due_node_lease().await),
        Arc::clone(&scripted) as Arc<dyn Interference>,
    );

    let other_kind = backend
        .claim_expired_repeatable(claim_id(), ExpiryKind::AttemptLease, 8, CLAIM_HOLD)
        .await
        .expect("another kind is not gated");

    assert_eq!(other_kind, Vec::new());
    assert_eq!(
        scripted
            .lost_claims
            .lock()
            .expect("not poisoned")
            .as_slice(),
        []
    );
    let ungated = ChaosBackend::new(
        Box::new(with_a_due_node_lease().await),
        Arc::new(Scripted::default()),
    );
    let answered = ungated
        .claim_expired_repeatable(claim_id(), ExpiryKind::NodeLease, 8, CLAIM_HOLD)
        .await
        .expect("no gate stands");
    assert_eq!(answered.len(), 1);
}

#[test]
fn a_chaos_backend_reports_the_capabilities_of_the_backend_it_wraps() {
    let backend = ChaosBackend::new(Box::new(memory()), Arc::new(Scripted::default()));

    assert_eq!(
        format!("{:?}", backend.capabilities()),
        format!("{:?}", memory().capabilities())
    );
}
