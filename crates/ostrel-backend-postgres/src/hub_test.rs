use std::task::Poll;

use ostrel_backend::BackendError;
use ostrel_backend::types::{
    CallState, Channel, Delivery, Event, EventStream, INBOX_CAPACITY, Seq,
};
use ostrel_gateway_proto::identifiers::CallId;

use super::*;
use crate::notices::record;

fn contracts_changed(seq: u64) -> Event {
    Event::ContractsChanged {
        seq: Seq::from(seq),
    }
}

fn call_changed(call_id: CallId, state: CallState) -> Event {
    Event::CallChanged { call_id, state }
}

/// What a notice of `event` on `channel` says when it reaches the node.
fn notice(channel: &Channel, event: &Event) -> String {
    let (name, record) = record(channel, event).unwrap();
    format!("{name}\t{record}")
}

/// The event the subscription holds now, or none if it holds nothing at this moment.
async fn held(events: &mut EventStream) -> Option<Event> {
    std::future::poll_fn(|cx| match events.as_mut().poll_next(cx) {
        Poll::Ready(event) => Poll::Ready(event),
        Poll::Pending => Poll::Ready(None),
    })
    .await
}

async fn everything_held(events: &mut EventStream) -> Vec<Event> {
    let mut all = Vec::new();
    while let Some(event) = held(events).await {
        all.push(event);
    }
    all
}

fn invalid(error: BackendError) -> String {
    match error {
        BackendError::Invalid { detail } => detail,
        other => panic!("expected Invalid, got {other:?}"),
    }
}

#[test]
fn a_subscription_to_no_channel_is_invalid() {
    let hub = Hub::new();

    let refused = hub.subscribe(&[]).err().unwrap();

    assert_eq!(
        invalid(refused),
        "a subscription needs at least one channel"
    );
}

#[test]
fn an_unsubscribe_from_no_channel_is_invalid() {
    let hub = Hub::new();

    let refused = hub.unsubscribe(&[]).unwrap_err();

    assert_eq!(
        invalid(refused),
        "an unsubscribe needs at least one channel"
    );
}

#[tokio::test]
async fn a_notice_reaches_every_subscription_of_its_channel_and_no_other() {
    let hub = Hub::new();
    let mut first = hub.subscribe(&[Channel::Contracts]).unwrap();
    let mut second = hub
        .subscribe(&[Channel::Membership, Channel::Contracts])
        .unwrap();
    let mut other = hub.subscribe(&[Channel::Membership]).unwrap();

    hub.receive(&notice(&Channel::Contracts, &contracts_changed(1)));

    assert_eq!(held(&mut first).await, Some(contracts_changed(1)));
    assert_eq!(held(&mut second).await, Some(contracts_changed(1)));
    assert_eq!(held(&mut other).await, None);
}

#[tokio::test]
async fn the_events_of_a_channel_are_held_in_the_order_they_arrived() {
    let hub = Hub::new();
    let mut events = hub.subscribe(&[Channel::Contracts]).unwrap();

    for seq in 1..=3 {
        hub.receive(&notice(&Channel::Contracts, &contracts_changed(seq)));
    }

    assert_eq!(
        everything_held(&mut events).await,
        [
            contracts_changed(1),
            contracts_changed(2),
            contracts_changed(3)
        ]
    );
}

#[tokio::test]
async fn a_notice_of_a_call_reaches_the_subscriptions_of_that_call_only() {
    let hub = Hub::new();
    let call_id = CallId::generate();
    let other_call_id = CallId::generate();
    let mut watching = hub.subscribe(&[Channel::Call(call_id)]).unwrap();
    let mut watching_other = hub.subscribe(&[Channel::Call(other_call_id)]).unwrap();

    hub.receive(&notice(
        &Channel::Call(call_id),
        &call_changed(call_id, CallState::Running),
    ));

    assert_eq!(
        held(&mut watching).await,
        Some(call_changed(call_id, CallState::Running))
    );
    assert_eq!(held(&mut watching_other).await, None);
}

#[tokio::test]
async fn unsubscribing_stops_a_channel_for_every_subscription_and_keeps_the_rest() {
    let hub = Hub::new();
    let mut both = hub
        .subscribe(&[Channel::Contracts, Channel::Membership])
        .unwrap();
    let mut only_contracts = hub.subscribe(&[Channel::Contracts]).unwrap();
    hub.receive(&notice(&Channel::Contracts, &contracts_changed(1)));

    hub.unsubscribe(&[Channel::Contracts]).unwrap();
    hub.receive(&notice(&Channel::Contracts, &contracts_changed(2)));
    hub.receive(&notice(
        &Channel::Membership,
        &Event::MembershipChanged {
            op: "acme.orders.v1.Orders/Create".parse().unwrap(),
        },
    ));

    assert_eq!(
        everything_held(&mut both).await,
        [
            contracts_changed(1),
            Event::MembershipChanged {
                op: "acme.orders.v1.Orders/Create".parse().unwrap()
            }
        ]
    );
    assert_eq!(
        everything_held(&mut only_contracts).await,
        [contracts_changed(1)]
    );
}

#[tokio::test]
async fn a_channel_unsubscribed_from_is_held_again_by_a_new_subscription() {
    let hub = Hub::new();
    let _old = hub.subscribe(&[Channel::Contracts]).unwrap();
    hub.unsubscribe(&[Channel::Contracts]).unwrap();

    let mut fresh = hub.subscribe(&[Channel::Contracts]).unwrap();
    hub.receive(&notice(&Channel::Contracts, &contracts_changed(2)));

    assert_eq!(everything_held(&mut fresh).await, [contracts_changed(2)]);
}

#[tokio::test]
async fn unsubscribing_from_a_channel_nobody_holds_changes_nothing() {
    let hub = Hub::new();
    let mut events = hub.subscribe(&[Channel::Contracts]).unwrap();

    hub.unsubscribe(&[Channel::Call(CallId::generate())])
        .unwrap();
    hub.receive(&notice(&Channel::Contracts, &contracts_changed(1)));

    assert_eq!(everything_held(&mut events).await, [contracts_changed(1)]);
}

#[tokio::test]
async fn a_dropped_subscription_is_forgotten_and_leaves_the_others_of_its_channels_delivering() {
    let hub = Hub::new();
    let dropped = hub.subscribe(&[Channel::Contracts]).unwrap();
    let mut kept = hub.subscribe(&[Channel::Contracts]).unwrap();
    assert_eq!(hub.open_subscriptions(), 2);

    drop(dropped);
    hub.receive(&notice(&Channel::Contracts, &contracts_changed(1)));

    assert_eq!(hub.open_subscriptions(), 1);
    assert_eq!(everything_held(&mut kept).await, [contracts_changed(1)]);
}

#[tokio::test]
async fn an_inbox_that_overflows_keeps_the_newest_events_and_ends_them_with_resumed() {
    let hub = Hub::new();
    let mut events = hub.subscribe(&[Channel::Contracts]).unwrap();
    let kept = u64::try_from(INBOX_CAPACITY).unwrap();

    for seq in 1..=kept + 2 {
        hub.receive(&notice(&Channel::Contracts, &contracts_changed(seq)));
    }

    let mut expected: Vec<Event> = (3..=kept + 2).map(contracts_changed).collect();
    expected.push(Event::Delivery(Delivery::Resumed));
    assert_eq!(everything_held(&mut events).await, expected);
    assert_eq!(held(&mut events).await, None, "Resumed is told once");
}

#[tokio::test]
async fn a_notice_that_is_not_readable_is_dropped_and_the_next_one_is_delivered() {
    let hub = Hub::new();
    let mut events = hub.subscribe(&[Channel::Contracts]).unwrap();

    hub.receive("contracts\tContractsChanged\tseven");
    hub.receive("not a notice");
    hub.receive(&notice(&Channel::Contracts, &contracts_changed(2)));

    assert_eq!(everything_held(&mut events).await, [contracts_changed(2)]);
}

#[tokio::test]
async fn the_first_connection_lost_interrupts_every_subscription_once() {
    let hub = Hub::new();
    let mut first = hub.subscribe(&[Channel::Contracts]).unwrap();
    let mut second = hub.subscribe(&[Channel::Membership]).unwrap();

    hub.connection_lost(0);
    hub.connection_lost(1);

    let interrupted = [Event::Delivery(Delivery::Interrupted)];
    assert_eq!(everything_held(&mut first).await, interrupted);
    assert_eq!(everything_held(&mut second).await, interrupted);
}

#[tokio::test]
async fn delivery_resumes_when_the_last_connection_that_was_lost_is_back() {
    let hub = Hub::new();
    let mut events = hub.subscribe(&[Channel::Contracts]).unwrap();
    hub.connection_lost(0);
    hub.connection_lost(1);
    assert_eq!(
        everything_held(&mut events).await,
        [Event::Delivery(Delivery::Interrupted)]
    );

    hub.connection_restored(0);
    let after_the_first = everything_held(&mut events).await;
    hub.connection_restored(1);
    let after_the_last = everything_held(&mut events).await;

    assert_eq!(after_the_first, Vec::<Event>::new());
    assert_eq!(after_the_last, [Event::Delivery(Delivery::Resumed)]);
}

#[tokio::test]
async fn a_connection_that_was_not_lost_and_is_restored_changes_nothing() {
    let hub = Hub::new();
    let mut events = hub.subscribe(&[Channel::Contracts]).unwrap();

    hub.connection_restored(0);

    assert_eq!(everything_held(&mut events).await, Vec::<Event>::new());
}

#[tokio::test]
async fn a_subscription_made_while_a_connection_is_down_starts_interrupted_and_is_resumed_with_the_rest()
 {
    let hub = Hub::new();
    hub.connection_lost(0);

    let mut late = hub.subscribe(&[Channel::Contracts]).unwrap();
    let at_the_start = everything_held(&mut late).await;
    hub.connection_restored(0);
    let at_the_end = everything_held(&mut late).await;

    assert_eq!(at_the_start, [Event::Delivery(Delivery::Interrupted)]);
    assert_eq!(at_the_end, [Event::Delivery(Delivery::Resumed)]);
}

#[tokio::test]
async fn a_subscription_made_after_delivery_came_back_starts_clean() {
    let hub = Hub::new();
    hub.connection_lost(0);
    hub.connection_restored(0);

    let mut fresh = hub.subscribe(&[Channel::Contracts]).unwrap();

    assert_eq!(everything_held(&mut fresh).await, Vec::<Event>::new());
}

#[tokio::test]
async fn a_dropped_subscription_is_told_nothing_when_a_connection_is_lost() {
    let hub = Hub::new();
    let dropped = hub.subscribe(&[Channel::Contracts]).unwrap();
    drop(dropped);

    hub.connection_lost(0);

    assert_eq!(hub.open_subscriptions(), 0);
}
