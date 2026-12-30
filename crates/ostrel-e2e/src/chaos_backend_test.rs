use std::sync::{Arc, Mutex};

use futures_util::{FutureExt as _, StreamExt as _};
use ostrel_backend::types::{
    CallState, Channel, ClaimRequest, DispatchSpec, Event, StreamDirection, StreamRef, Target,
};
use std::time::Duration;

use ostrel_backend::types::{ClaimContinuation, ClaimId, ExpiryKind, NodeInfo, Seq};
use ostrel_backend::{Backend, BackendError, ManualClock};
use ostrel_backend_memory::MemoryBackend;
use ostrel_gateway_proto::identifiers::{AttemptNumber, AttemptRef, Branch, CallId, GroupName};
use ostrel_values::{NodeId, Ts};

use super::*;

/// What a test tells the decorator: which notification kinds it drops and which methods it holds, and which
/// methods it was asked about.
#[derive(Default)]
struct Scripted {
    drops_call_changed: bool,
    drops_cancels: bool,
    holds_everything: bool,
    holds_delivery: std::sync::atomic::AtomicBool,
    said_delivery_held: std::sync::atomic::AtomicUsize,
    holds_delivery_of_calls: std::sync::atomic::AtomicBool,
    said_delivery_of_calls_held: std::sync::atomic::AtomicUsize,
    reached: Mutex<Vec<Event>>,
    asked_to_hold: Mutex<Vec<&'static str>>,
    /// The kind whose claims the gate holds while it stands.
    gated_claims: Mutex<Option<ExpiryKind>>,
    lost_claims: Mutex<Vec<(ExpiryKind, usize)>>,
}

impl Interference for Scripted {
    fn delivers(&self, event: &Event) -> bool {
        let dropped = (self.drops_call_changed && matches!(event, Event::CallChanged { .. }))
            || (self.drops_cancels && matches!(event, Event::CancelAttempt { .. }));
        !dropped
    }

    fn holds(&self, method: &'static str) -> bool {
        self.asked_to_hold
            .lock()
            .expect("the list is not poisoned")
            .push(method);
        self.holds_everything
    }

    fn holds_delivery(&self) -> bool {
        self.holds_delivery
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    fn held_delivery(&self) {
        self.said_delivery_held
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    fn holds_delivery_of_calls(&self) -> bool {
        self.holds_delivery_of_calls
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    fn held_delivery_of_calls(&self) {
        self.said_delivery_of_calls_held
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    fn reached(&self, event: &Event) {
        self.reached
            .lock()
            .expect("not poisoned")
            .push(event.clone());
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
        prefer: None,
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

/// Calls `$call` on a decorator whose interference holds everything and asserts that it never answers and that
/// the interference was asked about exactly the method `$method`.
macro_rules! assert_held {
    ($method:literal, |$backend:ident| $call:expr) => {{
        let scripted = Arc::new(Scripted {
            holds_everything: true,
            ..Scripted::default()
        });
        let $backend = ChaosBackend::new(
            Box::new(memory()),
            Arc::clone(&scripted) as Arc<dyn Interference>,
        );
        assert!(
            crate::interference::HOLDABLE_METHODS.contains(&$method),
            "`{}` is no method a scenario can hold",
            $method
        );
        assert!(
            $call.now_or_never().is_none(),
            "the held call of `{}` answered",
            $method
        );
        assert_eq!(
            *scripted
                .asked_to_hold
                .lock()
                .expect("the list is not poisoned"),
            vec![$method],
            "the methods the interference was asked about"
        );
    }};
}

#[tokio::test]
async fn a_call_of_any_backend_method_the_interference_holds_never_answers() {
    let call_id = CallId::generate();
    let stream = StreamRef {
        call_id,
        direction: StreamDirection::Down,
    };

    assert_held!("now", |backend| backend.now());
    assert_held!("calls", |backend| backend.calls_shown(
        ostrel_backend::types::CallFilter::default(),
        ostrel_backend::types::Page {
            after: None,
            limit: std::num::NonZeroU32::MIN,
        }
    ));
    assert_held!("layout_version", |backend| backend.layout_version());
    assert_held!("nodes", |backend| backend.nodes());
    assert_held!("node_leave", |backend| backend
        .node_leave(&NodeId::generate()));
    assert_held!("acquire_sampler", |backend| backend
        .acquire_sampler(&NodeId::generate(), Duration::from_secs(5)));
    assert_held!("release_sampler", |backend| backend
        .release_sampler(&NodeId::generate()));
    assert_held!("cluster_counts", |backend| backend.cluster_counts());
    assert_held!("contracts", |backend| backend.contracts(Seq::ZERO));
    assert_held!("call", |backend| backend.call(&call_id));
    assert_held!("call_status", |backend| backend.call_status(&call_id));
    assert_held!("result", |backend| backend.result(&call_id));
    assert_held!("branch_results", |backend| backend
        .branch_results(&call_id, &BTreeSet::new()));
    assert_held!("stream_state", |backend| backend.stream_state(&stream));
    assert_held!("read", |backend| backend.read(&stream, 0, 1));
    assert_held!("grant", |backend| backend.grant(&stream, 1, 1));
    assert_held!("dispatch", |backend| backend
        .dispatch(&call_id, dispatch_spec()));
    assert_held!("dispatch_and_claim", |backend| backend.dispatch_and_claim(
        &call_id,
        dispatch_spec(),
        LocalClaim {
            claim_id: ClaimId::generate(),
            reg_id: RegId::generate(),
            session_id: SessionId::try_from("session-1").expect("a session id"),
            node_id: NodeId::generate(),
            lease_ttl: Duration::from_secs(30),
        }
    ));
}

#[tokio::test]
async fn the_methods_a_scenario_can_hold_are_exactly_the_methods_of_the_backend_port() {
    let mut of_the_port: Vec<&str> = ostrel_backend::conformance::call_every_method(&memory())
        .await
        .iter()
        .map(|called| called.method)
        .collect();
    let mut holdable = crate::interference::HOLDABLE_METHODS.to_vec();
    of_the_port.sort_unstable();
    holdable.sort_unstable();

    assert_eq!(holdable, of_the_port);
}

#[tokio::test]
async fn a_call_the_interference_does_not_hold_answers_as_the_backend_does_whatever_else_is_held() {
    let backend = ChaosBackend::new(Box::new(memory()), Arc::new(Scripted::default()));

    let now = backend.now().now_or_never().expect("now answered at once");
    let layout = backend
        .layout_version()
        .now_or_never()
        .expect("layout_version answered at once");

    assert!(now.is_ok(), "{now:?}");
    assert!(layout.is_ok(), "{layout:?}");
}

/// Holds the first call of the method it is asked about and lets every later one pass.
#[derive(Default)]
struct HoldsTheFirstCall {
    asked: Mutex<usize>,
}

impl Interference for HoldsTheFirstCall {
    fn delivers(&self, _event: &Event) -> bool {
        true
    }

    fn holds(&self, _method: &'static str) -> bool {
        let mut asked = self.asked.lock().expect("not poisoned");
        *asked += 1;
        *asked == 1
    }

    fn holds_claims(&self, _kind: ExpiryKind) -> bool {
        false
    }

    fn lost_claim(&self, _kind: ExpiryKind, _entries: usize) {}
}

#[tokio::test]
async fn a_call_held_does_not_hold_the_call_of_the_same_method_that_comes_after_it() {
    let backend = ChaosBackend::new(Box::new(memory()), Arc::new(HoldsTheFirstCall::default()));
    let held_call = CallId::generate();
    let passing_call = CallId::generate();

    let mut held = Box::pin(backend.call(&held_call));
    assert!(
        held.as_mut().now_or_never().is_none(),
        "the first call was held"
    );
    let passed = backend
        .call(&passing_call)
        .now_or_never()
        .expect("the second call of the method answered at once");

    assert!(
        matches!(passed, Ok(None)),
        "the Backend knows no such call: {passed:?}"
    );
    assert!(
        held.as_mut().now_or_never().is_none(),
        "the held call is still held"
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
    let backend = MemoryBackend::new(Arc::<ManualClock>::clone(&clock));
    let node = NodeInfo {
        node_id: NodeId::generate(),
        version: "1.0.0".to_owned(),
        started_at: Ts::try_from(1_700_000_000_000_000_i64).expect("a time"),
        counts: None,
        lease_ends_at: None,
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
        .claim_expired(claim_id(), ExpiryKind::NodeLease, 8, CLAIM_HOLD)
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
        .claim_expired(claim_id(), ExpiryKind::NodeLease, 9, CLAIM_HOLD)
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
        .claim_expired(claim_id(), ExpiryKind::NodeLease, 8, CLAIM_HOLD)
        .await
        .unwrap_err();

    let repeated_with_another_batch = backend
        .claim_expired(claim_id(), ExpiryKind::NodeLease, 9, CLAIM_HOLD)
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
        .claim_expired(claim_id(), ExpiryKind::NodeLease, 8, CLAIM_HOLD)
        .await
        .unwrap_err();
    *scripted.gated_claims.lock().expect("not poisoned") = None;

    let repeated = backend
        .claim_expired(claim_id(), ExpiryKind::NodeLease, 8, CLAIM_HOLD)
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
        .claim_expired(claim_id(), ExpiryKind::AttemptLease, 8, CLAIM_HOLD)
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
        .claim_expired(claim_id(), ExpiryKind::NodeLease, 8, CLAIM_HOLD)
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

const FAILURE_BOUND: Duration = Duration::from_secs(10);

fn stop_notice(call_id: CallId) -> Event {
    Event::CancelAttempt {
        attempt: AttemptRef {
            call_id,
            branch: Branch::Unicast,
            attempt: AttemptNumber::FIRST,
        },
        reason: "no longer wanted".to_owned(),
    }
}

fn holding_delivery() -> Arc<Scripted> {
    let interference = Arc::new(Scripted::default());
    interference
        .holds_delivery
        .store(true, std::sync::atomic::Ordering::SeqCst);
    interference
}

fn release(interference: &Scripted) {
    interference
        .holds_delivery
        .store(false, std::sync::atomic::Ordering::SeqCst);
}

fn said_held(interference: &Scripted) -> usize {
    interference
        .said_delivery_held
        .load(std::sync::atomic::Ordering::SeqCst)
}

#[tokio::test]
async fn a_held_node_subscription_delivers_none_until_it_is_released_and_then_all_in_order() {
    let interference = holding_delivery();
    let backend = ChaosBackend::new(
        Box::new(memory()),
        Arc::clone(&interference) as Arc<dyn Interference>,
    );
    let node = NodeId::generate();
    let calls = [CallId::generate(), CallId::generate(), CallId::generate()];
    let mut events = backend
        .subscribe(&[Channel::Node(node)])
        .await
        .expect("the subscription opens");
    for call in calls {
        backend
            .notify(Channel::Node(node), stop_notice(call))
            .await
            .expect("the notification is published");
    }

    assert_eq!(events.next().now_or_never(), None);
    assert_eq!(said_held(&interference), 1);
    release(&interference);

    for call in calls {
        let delivered = tokio::time::timeout(FAILURE_BOUND, events.next())
            .await
            .expect("the released delivery answers");
        assert_eq!(delivered, Some(stop_notice(call)));
    }
}

#[tokio::test]
async fn holding_the_delivery_of_node_channels_holds_no_call_subscription() {
    let interference = holding_delivery();
    let backend = ChaosBackend::new(
        Box::new(memory()),
        Arc::clone(&interference) as Arc<dyn Interference>,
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

    assert_eq!(events.next().now_or_never(), Some(Some(changed(call_id))));
    assert_eq!(said_held(&interference), 0);
}

fn holding_the_delivery_of_calls() -> Arc<Scripted> {
    let interference = Arc::new(Scripted::default());
    interference
        .holds_delivery_of_calls
        .store(true, std::sync::atomic::Ordering::SeqCst);
    interference
}

fn said_the_delivery_of_calls_held(interference: &Scripted) -> usize {
    interference
        .said_delivery_of_calls_held
        .load(std::sync::atomic::Ordering::SeqCst)
}

#[tokio::test]
async fn a_held_call_subscription_delivers_none_until_it_is_released_and_then_all_in_order() {
    let interference = holding_the_delivery_of_calls();
    let backend = ChaosBackend::new(
        Box::new(memory()),
        Arc::clone(&interference) as Arc<dyn Interference>,
    );
    let call_id = CallId::generate();
    let mut events = backend
        .subscribe(&[Channel::Call(call_id)])
        .await
        .expect("the subscription opens");
    for event in [changed(call_id), activity(call_id)] {
        backend
            .notify(Channel::Call(call_id), event)
            .await
            .expect("the notification is published");
    }

    assert_eq!(events.next().now_or_never(), None);
    assert_eq!(said_the_delivery_of_calls_held(&interference), 1);
    assert_eq!(said_held(&interference), 0);
    interference
        .holds_delivery_of_calls
        .store(false, std::sync::atomic::Ordering::SeqCst);

    for event in [changed(call_id), activity(call_id)] {
        let delivered = tokio::time::timeout(FAILURE_BOUND, events.next())
            .await
            .expect("the released delivery answers");
        assert_eq!(delivered, Some(event));
    }
}

#[tokio::test]
async fn holding_the_delivery_of_calls_holds_no_node_subscription() {
    let interference = holding_the_delivery_of_calls();
    let backend = ChaosBackend::new(
        Box::new(memory()),
        Arc::clone(&interference) as Arc<dyn Interference>,
    );
    let node = NodeId::generate();
    let call = CallId::generate();
    let mut events = backend
        .subscribe(&[Channel::Node(node)])
        .await
        .expect("the subscription opens");
    backend
        .notify(Channel::Node(node), stop_notice(call))
        .await
        .expect("the notification is published");

    assert_eq!(events.next().now_or_never(), Some(Some(stop_notice(call))));
    assert_eq!(said_the_delivery_of_calls_held(&interference), 0);
}

#[tokio::test]
async fn a_node_subscription_that_is_not_held_delivers_at_once_and_says_nothing() {
    let interference = Arc::new(Scripted::default());
    let backend = ChaosBackend::new(
        Box::new(memory()),
        Arc::clone(&interference) as Arc<dyn Interference>,
    );
    let node = NodeId::generate();
    let call = CallId::generate();
    let mut events = backend
        .subscribe(&[Channel::Node(node)])
        .await
        .expect("the subscription opens");
    backend
        .notify(Channel::Node(node), stop_notice(call))
        .await
        .expect("the notification is published");

    assert_eq!(events.next().now_or_never(), Some(Some(stop_notice(call))));
    assert_eq!(said_held(&interference), 0);
}

#[tokio::test]
async fn a_node_subscription_reports_none_of_the_notifications_it_drops() {
    let interference = Arc::new(Scripted {
        drops_cancels: true,
        ..Scripted::default()
    });
    let backend = ChaosBackend::new(
        Box::new(memory()),
        Arc::clone(&interference) as Arc<dyn Interference>,
    );
    let node = NodeId::generate();
    let mut events = backend
        .subscribe(&[Channel::Node(node)])
        .await
        .expect("the subscription opens");
    backend
        .notify(Channel::Node(node), stop_notice(CallId::generate()))
        .await
        .expect("the notification is published");

    assert_eq!(events.next().now_or_never(), None);
    assert!(
        interference
            .reached
            .lock()
            .expect("not poisoned")
            .is_empty()
    );
}

#[tokio::test]
async fn every_subscription_reports_what_it_delivers_in_the_order_it_is_read() {
    let interference = Arc::new(Scripted::default());
    let backend = ChaosBackend::new(
        Box::new(memory()),
        Arc::clone(&interference) as Arc<dyn Interference>,
    );
    let node = NodeId::generate();
    let (first, second) = (CallId::generate(), CallId::generate());
    let mut on_the_node = backend
        .subscribe(&[Channel::Node(node)])
        .await
        .expect("the subscription opens");
    let mut on_the_call = backend
        .subscribe(&[Channel::Call(first)])
        .await
        .expect("the subscription opens");
    for call in [first, second] {
        backend
            .notify(Channel::Node(node), stop_notice(call))
            .await
            .expect("the notification is published");
    }
    backend
        .notify(Channel::Call(first), changed(first))
        .await
        .expect("the notification is published");

    assert_eq!(
        on_the_node.next().now_or_never(),
        Some(Some(stop_notice(first)))
    );
    assert_eq!(
        on_the_node.next().now_or_never(),
        Some(Some(stop_notice(second)))
    );
    assert_eq!(
        on_the_call.next().now_or_never(),
        Some(Some(changed(first)))
    );
    assert_eq!(
        *interference.reached.lock().expect("not poisoned"),
        vec![stop_notice(first), stop_notice(second), changed(first)]
    );
}

/// Pauses the first call it is asked about until the test ends the pause.
#[derive(Default)]
struct PausesTheFirstCall {
    asked: Mutex<usize>,
    ended: std::sync::atomic::AtomicBool,
    notice: Arc<tokio::sync::Notify>,
}

impl Interference for PausesTheFirstCall {
    fn delivers(&self, _event: &Event) -> bool {
        true
    }

    fn holds(&self, _method: &'static str) -> bool {
        false
    }

    fn pauses(&self, _method: &'static str) -> Option<String> {
        let mut asked = self.asked.lock().expect("not poisoned");
        *asked += 1;
        (*asked == 1).then(|| "first".to_owned())
    }

    fn still_paused(&self, pause: &str) -> bool {
        pause == "first" && !self.ended.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn pause_ended(&self) -> Arc<tokio::sync::Notify> {
        Arc::clone(&self.notice)
    }

    fn holds_claims(&self, _kind: ExpiryKind) -> bool {
        false
    }

    fn lost_claim(&self, _kind: ExpiryKind, _entries: usize) {}
}

#[tokio::test]
async fn a_paused_call_goes_on_to_the_backend_once_its_pause_ended_and_the_call_after_it_passes_at_once()
 {
    let interference = Arc::new(PausesTheFirstCall::default());
    let backend = ChaosBackend::new(
        Box::new(memory()),
        Arc::clone(&interference) as Arc<dyn Interference>,
    );
    let paused_call = CallId::generate();
    let passing_call = CallId::generate();

    let mut paused = Box::pin(backend.call(&paused_call));
    assert!(
        paused.as_mut().now_or_never().is_none(),
        "the first call is paused"
    );
    let after_it = backend
        .call(&passing_call)
        .now_or_never()
        .expect("the call after the paused one answered at once");
    assert!(matches!(after_it, Ok(None)), "{after_it:?}");
    interference
        .ended
        .store(true, std::sync::atomic::Ordering::SeqCst);
    interference.notice.notify_waiters();

    let answered = tokio::time::timeout(FAILURE_BOUND, paused)
        .await
        .expect("the paused call went on once its pause ended");

    assert!(matches!(answered, Ok(None)), "{answered:?}");
}

/// A paused call looks again at its pause when it is told the pause ended and at no other time: the flag flips,
/// the clock moves by a minute, and the call is still paused; the notice is what ends the pause.
#[tokio::test(start_paused = true)]
async fn a_paused_call_notices_the_end_of_its_pause_by_the_notice_and_not_by_the_time_that_passes()
{
    let interference = Arc::new(PausesTheFirstCall::default());
    let backend = ChaosBackend::new(
        Box::new(memory()),
        Arc::clone(&interference) as Arc<dyn Interference>,
    );
    let call_id = CallId::generate();
    let mut paused = Box::pin(backend.call(&call_id));
    assert!(
        paused.as_mut().now_or_never().is_none(),
        "the call is paused"
    );
    interference
        .ended
        .store(true, std::sync::atomic::Ordering::SeqCst);

    tokio::time::advance(Duration::from_mins(1)).await;
    assert!(
        paused.as_mut().now_or_never().is_none(),
        "a minute of the clock did not end a pause nobody announced"
    );
    interference.notice.notify_waiters();
    let answered = paused.await;

    assert!(matches!(answered, Ok(None)), "{answered:?}");
}

/// Fails every call of one method and passes the others.
struct FailsOnly(&'static str);

impl Interference for FailsOnly {
    fn delivers(&self, _event: &Event) -> bool {
        true
    }

    fn holds(&self, _method: &'static str) -> bool {
        false
    }

    fn fails(&self, method: &'static str) -> bool {
        method == self.0
    }

    fn holds_claims(&self, _kind: ExpiryKind) -> bool {
        false
    }

    fn lost_claim(&self, _kind: ExpiryKind, _entries: usize) {}
}

fn node_info() -> NodeInfo {
    NodeInfo {
        node_id: NodeId::generate(),
        version: "1.0.0".to_owned(),
        started_at: Ts::try_from(1_700_000_000_000_000_i64).expect("a time"),
        counts: None,
        lease_ends_at: None,
    }
}

#[tokio::test]
async fn a_call_the_interference_fails_answers_ambiguous_and_the_backend_applies_nothing() {
    let backend = ChaosBackend::new(Box::new(memory()), Arc::new(FailsOnly("node_heartbeat")));

    let failed = backend
        .node_heartbeat(&node_info(), Duration::from_secs(15))
        .await;
    let known = backend.nodes().await.expect("the Backend answers");

    assert!(
        matches!(failed, Err(BackendError::Ambiguous { .. })),
        "{failed:?}"
    );
    assert_eq!(known, Vec::new(), "the failed heartbeat reached nothing");
}

#[tokio::test]
async fn a_call_of_another_method_than_the_one_the_interference_fails_answers_as_the_backend_does()
{
    let backend = ChaosBackend::new(Box::new(memory()), Arc::new(FailsOnly("grant")));
    let call_id = CallId::generate();

    let answered = backend.call(&call_id).await;

    assert!(matches!(answered, Ok(None)), "{answered:?}");
}

/// Pauses the one method it is told to, and records every method it is asked about, in order.
struct PausesOneMethod {
    method: &'static str,
    asked: Mutex<Vec<&'static str>>,
    ended: std::sync::atomic::AtomicBool,
    notice: Arc<tokio::sync::Notify>,
}

impl Interference for PausesOneMethod {
    fn delivers(&self, _event: &Event) -> bool {
        true
    }

    fn holds(&self, _method: &'static str) -> bool {
        false
    }

    fn pauses(&self, method: &'static str) -> Option<String> {
        self.asked.lock().expect("not poisoned").push(method);
        (method == self.method).then(|| "answer".to_owned())
    }

    fn still_paused(&self, pause: &str) -> bool {
        pause == "answer" && !self.ended.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn pause_ended(&self) -> Arc<tokio::sync::Notify> {
        Arc::clone(&self.notice)
    }

    fn holds_claims(&self, _kind: ExpiryKind) -> bool {
        false
    }

    fn lost_claim(&self, _kind: ExpiryKind, _entries: usize) {}
}

fn claim_of_a_registration() -> ClaimRequest {
    ClaimRequest {
        claim_id: ClaimId::generate(),
        reg_id: RegId::generate(),
        session_id: SessionId::try_from("session-1").expect("a session id"),
        node_id: NodeId::generate(),
        max: 1,
        lease_ttl: Duration::from_secs(30),
        continuation: None,
    }
}

#[tokio::test]
async fn a_claim_whose_answer_is_paused_asks_after_the_backend_answered_and_answers_once_the_pause_ended()
 {
    let interference = Arc::new(PausesOneMethod {
        method: crate::interference::CLAIM_ANSWER,
        asked: Mutex::default(),
        ended: std::sync::atomic::AtomicBool::new(false),
        notice: Arc::default(),
    });
    let backend = ChaosBackend::new(
        Box::new(memory()),
        Arc::clone(&interference) as Arc<dyn Interference>,
    );

    let request = ClaimRequest {
        continuation: Some(
            ClaimContinuation::try_from("left-here").expect("the continuation is not empty"),
        ),
        ..claim_of_a_registration()
    };
    let mut claiming = Box::pin(backend.claim_invocations(request.clone()));
    assert!(
        claiming.as_mut().now_or_never().is_none(),
        "the answer of the claim is paused"
    );
    assert_eq!(
        *interference.asked.lock().expect("not poisoned"),
        vec!["claim_invocations", crate::interference::CLAIM_ANSWER],
        "the claim was asked about first, its answer after the Backend gave it"
    );
    interference
        .ended
        .store(true, std::sync::atomic::Ordering::SeqCst);
    interference.notice.notify_waiters();

    let answered = tokio::time::timeout(FAILURE_BOUND, claiming)
        .await
        .expect("the claim answered once its pause ended");

    let direct = memory().claim_invocations(request.clone()).await;
    let refusal = format!(
        "\"left-here\" is not a continuation handed out by a claim of registration {}",
        request.reg_id
    );
    assert_eq!(
        (format!("{answered:?}"), format!("{direct:?}")),
        (
            format!("Err(Invalid {{ detail: {refusal:?} }})"),
            format!("Err(Invalid {{ detail: {refusal:?} }})")
        ),
        "the answer is the refusal the Backend gave the claim, whole"
    );
}

#[tokio::test]
async fn a_listing_for_display_reaches_the_backend_it_decorates_and_names_the_shard_that_did_not_answer()
 {
    use ostrel_backend::conformance::FaultyBackend;
    use ostrel_backend::types::{CallFilter, CallsShown, Page};
    use ostrel_backend::{ShardCount, ShardIndex, ShardedBackend, SlotMap};

    let clock = Arc::new(ManualClock::new(
        Ts::try_from(1_700_000_000_000_000_i64).expect("a time"),
    ));
    let shards = (0..2)
        .map(|_| FaultyBackend::new(MemoryBackend::new(Arc::<ManualClock>::clone(&clock))))
        .collect();
    let sharded = ShardedBackend::new(SlotMap::new(ShardCount::new(2).unwrap()), shards).unwrap();
    sharded
        .shard(ShardIndex::new(1))
        .unwrap()
        .faults()
        .make_unavailable(u32::MAX);
    let backend = ChaosBackend::new(
        Box::new(sharded),
        Arc::new(Scripted::default()) as Arc<dyn Interference>,
    );

    let shown = backend
        .calls_shown(
            CallFilter::default(),
            Page {
                after: None,
                limit: std::num::NonZeroU32::MIN,
            },
        )
        .await
        .expect("the listing for display answers");

    assert!(matches!(shown, CallsShown::Partial { .. }), "{shown:?}");
    assert_eq!(shown.unanswered(), [ShardIndex::new(1)]);
}
