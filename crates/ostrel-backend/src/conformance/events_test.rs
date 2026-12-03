use std::pin::Pin;
use std::task::{Context, Poll};

use futures_core::Stream;

use super::*;
use crate::types::Seq;

/// Yields its events, then either ends or stays pending forever.
struct Scripted {
    events: Vec<Event>,
    then: Then,
}

enum Then {
    End,
    Pend,
}

impl Stream for Scripted {
    type Item = Event;

    fn poll_next(mut self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<Event>> {
        if !self.events.is_empty() {
            return Poll::Ready(Some(self.events.remove(0)));
        }
        match self.then {
            Then::End => Poll::Ready(None),
            Then::Pend => Poll::Pending,
        }
    }
}

fn scripted(events: Vec<Event>, then: Then) -> EventStream {
    Box::pin(Scripted { events, then })
}

#[tokio::test]
async fn returns_the_next_notification_in_order() {
    let mut events = scripted(
        vec![
            Event::ContractsChanged { seq: Seq::from(1) },
            Event::ContractsChanged { seq: Seq::from(2) },
        ],
        Then::Pend,
    );

    assert_eq!(
        next_event(&mut events).await.unwrap(),
        Event::ContractsChanged { seq: Seq::from(1) }
    );
    assert_eq!(
        next_event(&mut events).await.unwrap(),
        Event::ContractsChanged { seq: Seq::from(2) }
    );
}

#[tokio::test(start_paused = true)]
async fn fails_when_no_notification_arrives_within_the_wait() {
    let mut events = scripted(Vec::new(), Then::Pend);

    let error = next_event(&mut events).await.unwrap_err();

    assert!(
        matches!(error, ConformanceError::NoEvent { waited } if waited == EVENT_WAIT),
        "{error:?}"
    );
}

#[tokio::test]
async fn fails_when_the_subscription_ends() {
    let mut events = scripted(Vec::new(), Then::End);

    let error = next_event(&mut events).await.unwrap_err();

    assert!(
        matches!(error, ConformanceError::SubscriptionEnded),
        "{error:?}"
    );
}

#[tokio::test]
async fn awaits_a_notification_skipping_the_ones_before_it() {
    let mut events = scripted(
        vec![
            Event::ContractsChanged { seq: Seq::from(1) },
            Event::ContractsChanged { seq: Seq::from(2) },
            Event::ContractsChanged { seq: Seq::from(3) },
        ],
        Then::Pend,
    );

    await_event(&mut events, &Event::ContractsChanged { seq: Seq::from(2) })
        .await
        .unwrap();

    assert_eq!(
        next_event(&mut events).await.unwrap(),
        Event::ContractsChanged { seq: Seq::from(3) }
    );
}

#[tokio::test(start_paused = true)]
async fn fails_when_the_awaited_notification_never_arrives() {
    let mut events = scripted(
        vec![Event::ContractsChanged { seq: Seq::from(1) }],
        Then::Pend,
    );

    let error = await_event(&mut events, &Event::ContractsChanged { seq: Seq::from(2) })
        .await
        .unwrap_err();

    assert!(
        matches!(error, ConformanceError::NoEvent { waited } if waited == EVENT_WAIT),
        "{error:?}"
    );
}
