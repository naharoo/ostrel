use std::num::NonZeroU64;

use bytes::Bytes;
use ostrel_backend::types::{Invocation, RevisionNumber, SessionId, SpanId, Ts};
use ostrel_proto::identifiers::{
    AttemptNumber, AttemptRef, Branch, CallId, GroupName, OpId, RegId,
};
use ostrel_proto::ostrel::gateway::v1::{ExchangePattern, TraceContext};
use tokio::sync::mpsc;

use super::*;

const CREATE: &str = "acme.orders.v1.Orders/Create";
const CANCEL: &str = "acme.orders.v1.Orders/Cancel";

fn op(name: &str) -> OpId {
    name.parse().expect("the test op is valid")
}

fn group(name: &str) -> GroupName {
    name.parse().expect("the test group name is valid")
}

fn terms(reg_id: RegId, session: &str, group_name: &str, ops: &[&str]) -> SeatTerms {
    SeatTerms {
        reg_id,
        session_id: SessionId::try_from(session).expect("the test session id is not empty"),
        group: group(group_name),
        ops: ops.iter().map(|name| op(name)).collect(),
    }
}

fn invocation(call_id: CallId) -> Invocation {
    Invocation {
        forwarded_token: None,
        attempt_ref: AttemptRef {
            call_id,
            branch: Branch::Unicast,
            attempt: AttemptNumber::FIRST,
        },
        op: op(CREATE),
        revision: RevisionNumber::try_from(1).expect("revision one is valid"),
        exchange_pattern: ExchangePattern::RequestResponse,
        deadline: Ts::UNIX_EPOCH,
        idempotency_key: None,
        payload: Bytes::new(),
        metadata: Bytes::new(),
        forward: Bytes::new(),
        trace: TraceContext::default(),
        lease_expires_at: Ts::UNIX_EPOCH,
        tenant: String::new(),
        declared_errors: Vec::new(),
        progress_interval: None,
        attempt_deadline: None,
        attempt_span_id: SpanId::from_nonzero(NonZeroU64::MIN),
        encrypt_payloads: false,
    }
}

/// Ids in the order a `BTreeMap` of them reads, whatever the draw gave.
fn three_ids_in_order() -> [RegId; 3] {
    let mut ids = [RegId::generate(), RegId::generate(), RegId::generate()];
    ids.sort();
    ids
}

fn picked(seats: &LocalSeats, name: &str, group_name: &str) -> Option<RegId> {
    seats
        .pick(&op(name), &group(group_name))
        .map(|seat| seat.reg_id)
}

#[tokio::test]
async fn an_enrolled_seat_is_picked_for_its_op_and_group_with_its_session() {
    let seats = LocalSeats::new();
    let reg_id = RegId::generate();
    let (sender, _deliveries) = mpsc::channel(4);
    let _enrolment = seats.enrol(terms(reg_id, "s-1", "eu", &[CREATE]), sender);

    assert_eq!(
        seats.pick(&op(CREATE), &group("eu")),
        Some(PickedSeat {
            reg_id,
            session_id: SessionId::try_from("s-1").expect("the test session id is not empty"),
        })
    );
}

#[tokio::test]
async fn no_seat_is_picked_for_another_op_another_group_or_when_none_is_enrolled() {
    let seats = LocalSeats::new();
    assert_eq!(
        picked(&seats, CREATE, "eu"),
        None,
        "nothing is enrolled yet"
    );
    let (sender, _deliveries) = mpsc::channel(4);
    let _enrolment = seats.enrol(terms(RegId::generate(), "s-1", "eu", &[CREATE]), sender);

    assert_eq!(
        picked(&seats, CANCEL, "eu"),
        None,
        "the seat does not serve that op"
    );
    assert_eq!(
        picked(&seats, CREATE, "us"),
        None,
        "the seat is of another group"
    );
}

#[tokio::test]
async fn the_seats_of_a_group_are_picked_in_turn_and_the_turn_wraps_around() {
    let seats = LocalSeats::new();
    let [first, second, third] = three_ids_in_order();
    let (sender, _deliveries) = mpsc::channel(4);
    let _held: Vec<_> = [third, first, second]
        .into_iter()
        .map(|reg_id| seats.enrol(terms(reg_id, "s-1", "eu", &[CREATE]), sender.clone()))
        .collect();

    let picks: Vec<_> = (0..5).map(|_| picked(&seats, CREATE, "eu")).collect();

    assert_eq!(
        picks,
        vec![
            Some(first),
            Some(second),
            Some(third),
            Some(first),
            Some(second)
        ]
    );
}

#[tokio::test]
async fn a_withdrawn_seat_is_no_longer_picked_and_the_others_keep_their_turn() {
    let seats = LocalSeats::new();
    let [first, second, third] = three_ids_in_order();
    let (sender, _deliveries) = mpsc::channel(4);
    let _first = seats.enrol(terms(first, "s-1", "eu", &[CREATE]), sender.clone());
    let withdrawn = seats.enrol(terms(second, "s-1", "eu", &[CREATE]), sender.clone());
    let _third = seats.enrol(terms(third, "s-1", "eu", &[CREATE]), sender);
    assert_eq!(picked(&seats, CREATE, "eu"), Some(first));

    drop(withdrawn);

    assert_eq!(picked(&seats, CREATE, "eu"), Some(third));
    assert_eq!(picked(&seats, CREATE, "eu"), Some(first));
}

#[tokio::test]
async fn enrolling_a_registration_again_replaces_its_seat_and_the_old_enrolment_withdraws_nothing()
{
    let seats = LocalSeats::new();
    let reg_id = RegId::generate();
    let (old_sender, mut old_deliveries) = mpsc::channel(4);
    let (new_sender, mut new_deliveries) = mpsc::channel(4);
    let old = seats.enrol(terms(reg_id, "s-old", "eu", &[CREATE]), old_sender);
    let _new = seats.enrol(terms(reg_id, "s-new", "eu", &[CREATE]), new_sender);

    drop(old);

    assert_eq!(
        seats
            .pick(&op(CREATE), &group("eu"))
            .map(|seat| seat.session_id),
        Some(SessionId::try_from("s-new").expect("the test session id is not empty")),
        "the seat of the newer Session stays after the older enrolment is dropped"
    );
    let call_id = CallId::generate();
    seats
        .deliver(LocalDelivery {
            reg_id,
            invocation: invocation(call_id),
        })
        .expect("the newer seat takes the delivery");
    assert_eq!(
        new_deliveries
            .recv()
            .await
            .map(|delivery| delivery.invocation.attempt_ref.call_id),
        Some(call_id)
    );
    assert!(
        old_deliveries.try_recv().is_err(),
        "nothing reached the replaced seat's channel"
    );
}

#[tokio::test]
async fn a_delivery_reaches_the_channel_of_the_seat_of_its_registration_exactly() {
    let seats = LocalSeats::new();
    let reg_id = RegId::generate();
    let other = RegId::generate();
    let (sender, mut deliveries) = mpsc::channel(4);
    let (other_sender, mut other_deliveries) = mpsc::channel(4);
    let _enrolment = seats.enrol(terms(reg_id, "s-1", "eu", &[CREATE]), sender);
    let _other = seats.enrol(terms(other, "s-2", "eu", &[CREATE]), other_sender);
    let call_id = CallId::generate();

    seats
        .deliver(LocalDelivery {
            reg_id,
            invocation: invocation(call_id),
        })
        .expect("the seat takes the delivery");

    assert_eq!(
        deliveries.recv().await,
        Some(LocalDelivery {
            reg_id,
            invocation: invocation(call_id),
        })
    );
    assert!(
        other_deliveries.try_recv().is_err(),
        "the other seat got nothing"
    );
}

#[tokio::test]
async fn a_delivery_to_a_withdrawn_seat_or_a_closed_channel_is_gone() {
    let seats = LocalSeats::new();
    let unknown = LocalDelivery {
        reg_id: RegId::generate(),
        invocation: invocation(CallId::generate()),
    };
    assert_eq!(
        seats.deliver(unknown),
        Err(Undelivered::Gone),
        "no seat was enrolled"
    );

    let reg_id = RegId::generate();
    let (sender, deliveries) = mpsc::channel(4);
    let enrolment = seats.enrol(terms(reg_id, "s-1", "eu", &[CREATE]), sender);
    drop(deliveries);
    let delivery = LocalDelivery {
        reg_id,
        invocation: invocation(CallId::generate()),
    };
    assert_eq!(
        seats.deliver(delivery.clone()),
        Err(Undelivered::Gone),
        "the Session stopped reading"
    );

    drop(enrolment);
    assert_eq!(
        seats.deliver(delivery),
        Err(Undelivered::Gone),
        "the seat was withdrawn"
    );
}

#[tokio::test]
async fn a_delivery_to_a_full_channel_is_refused_as_full_and_keeps_what_the_channel_holds() {
    let seats = LocalSeats::new();
    let reg_id = RegId::generate();
    let (sender, mut deliveries) = mpsc::channel(1);
    let _enrolment = seats.enrol(terms(reg_id, "s-1", "eu", &[CREATE]), sender);
    let first = CallId::generate();
    seats
        .deliver(LocalDelivery {
            reg_id,
            invocation: invocation(first),
        })
        .expect("the channel has room for one");

    let refused = seats.deliver(LocalDelivery {
        reg_id,
        invocation: invocation(CallId::generate()),
    });

    assert_eq!(refused, Err(Undelivered::Full));
    assert_eq!(
        deliveries
            .recv()
            .await
            .map(|delivery| delivery.invocation.attempt_ref.call_id),
        Some(first)
    );
}
