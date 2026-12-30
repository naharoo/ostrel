use std::num::NonZeroU64;
use std::task::{Context, Waker};

use bytes::Bytes;
use ostrel_backend::types::{Invocation, RevisionNumber, SessionId, SpanId, Ts};
use ostrel_gateway_proto::identifiers::{
    AttemptNumber, AttemptRef, Branch, CallId, GroupName, OpId, RegId,
};
use ostrel_gateway_proto::ostrel::gateway::v1::{ExchangePattern, TraceContext};
use tokio::sync::mpsc;

use super::*;

/// The credits a seat of these tests claims with, which no test spends.
const MORE_THAN_ANY_TEST_CLAIMS: u32 = 1_000;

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
        credits: UnpromisedCredits::granted(MORE_THAN_ANY_TEST_CLAIMS),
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
        .reserve(&op(name), &group(group_name))
        .map(|seat| seat.reg_id())
}

#[tokio::test]
async fn an_enrolled_seat_is_reserved_for_its_op_and_group_with_its_session() {
    let seats = LocalSeats::new();
    let reg_id = RegId::generate();
    let (sender, _deliveries) = mpsc::channel(4);
    let _enrolment = seats.enrol(terms(reg_id, "s-1", "eu", &[CREATE]), sender);

    let seat = seats
        .reserve(&op(CREATE), &group("eu"))
        .expect("the enrolled seat has room");
    assert_eq!(seat.reg_id(), reg_id);
    assert_eq!(
        *seat.session_id(),
        SessionId::try_from("s-1").expect("the test session id is not empty")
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

    let seat = seats
        .reserve(&op(CREATE), &group("eu"))
        .expect("the seat of the newer Session stays after the older enrolment is dropped");
    assert_eq!(
        *seat.session_id(),
        SessionId::try_from("s-new").expect("the test session id is not empty")
    );
    let call_id = CallId::generate();
    seat.deliver(invocation(call_id))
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
async fn a_delivery_reaches_the_channel_of_the_seat_it_was_reserved_in_exactly() {
    let seats = LocalSeats::new();
    let [first, second, _] = three_ids_in_order();
    let (sender, mut deliveries) = mpsc::channel(4);
    let (other_sender, mut other_deliveries) = mpsc::channel(4);
    let _enrolment = seats.enrol(terms(first, "s-1", "eu", &[CREATE]), sender);
    let _other = seats.enrol(terms(second, "s-2", "eu", &[CREATE]), other_sender);
    let call_id = CallId::generate();
    let seat = seats
        .reserve(&op(CREATE), &group("eu"))
        .expect("a seat has room");
    assert_eq!(seat.reg_id(), first);

    seat.deliver(invocation(call_id))
        .expect("the seat takes the delivery");

    let delivered = deliveries
        .recv()
        .await
        .expect("the delivery is in the channel");
    assert_eq!(
        (delivered.reg_id, delivered.invocation),
        (first, invocation(call_id))
    );
    assert!(
        other_deliveries.try_recv().is_err(),
        "the other seat got nothing"
    );
}

#[tokio::test]
async fn a_seat_that_was_withdrawn_or_whose_session_stopped_reading_is_not_reserved() {
    let seats = LocalSeats::new();
    let [first, second, third] = three_ids_in_order();
    let (gone_sender, gone_deliveries) = mpsc::channel(4);
    let (sender, _deliveries) = mpsc::channel(4);
    let _gone = seats.enrol(terms(first, "s-1", "eu", &[CREATE]), gone_sender);
    let withdrawn = seats.enrol(terms(second, "s-1", "eu", &[CREATE]), sender.clone());
    let _third = seats.enrol(terms(third, "s-1", "eu", &[CREATE]), sender);
    drop(gone_deliveries);
    drop(withdrawn);

    assert_eq!(picked(&seats, CREATE, "eu"), Some(third));
    assert_eq!(
        picked(&seats, CREATE, "eu"),
        Some(third),
        "the turn comes round to the only seat that can take a delivery"
    );
}

#[tokio::test]
async fn nothing_is_reserved_where_every_seat_is_closed() {
    let seats = LocalSeats::new();
    let (sender, deliveries) = mpsc::channel(4);
    let _enrolment = seats.enrol(terms(RegId::generate(), "s-1", "eu", &[CREATE]), sender);
    drop(deliveries);

    assert_eq!(picked(&seats, CREATE, "eu"), None);
}

#[tokio::test]
async fn a_delivery_after_the_session_stopped_reading_is_refused_as_closed() {
    let seats = LocalSeats::new();
    let (sender, deliveries) = mpsc::channel(4);
    let _enrolment = seats.enrol(terms(RegId::generate(), "s-1", "eu", &[CREATE]), sender);
    let seat = seats
        .reserve(&op(CREATE), &group("eu"))
        .expect("the seat has room");
    drop(deliveries);

    assert_eq!(
        seat.deliver(invocation(CallId::generate())),
        Err(SeatClosed)
    );
}

#[tokio::test]
async fn a_seat_with_no_room_is_not_reserved_until_the_session_has_read_and_a_dropped_reservation_gives_its_room_back()
 {
    let seats = LocalSeats::new();
    let reg_id = RegId::generate();
    let (sender, mut deliveries) = mpsc::channel(1);
    let _enrolment = seats.enrol(terms(reg_id, "s-1", "eu", &[CREATE]), sender);
    let first = CallId::generate();

    let held = seats
        .reserve(&op(CREATE), &group("eu"))
        .expect("the channel has room for one");
    assert_eq!(
        picked(&seats, CREATE, "eu"),
        None,
        "the room is taken by the reservation"
    );
    drop(held);
    let seat = seats
        .reserve(&op(CREATE), &group("eu"))
        .expect("a dropped reservation gives its room back");
    seat.deliver(invocation(first))
        .expect("the seat takes the delivery");
    assert_eq!(
        picked(&seats, CREATE, "eu"),
        None,
        "the delivery fills the channel until the Session reads it"
    );
    assert_eq!(
        deliveries
            .recv()
            .await
            .map(|delivery| delivery.invocation.attempt_ref.call_id),
        Some(first)
    );
    assert_eq!(picked(&seats, CREATE, "eu"), Some(reg_id));
}

fn terms_granted(reg_id: RegId, credits: &Arc<UnpromisedCredits>) -> SeatTerms {
    SeatTerms {
        credits: Arc::clone(credits),
        ..terms(reg_id, "s-1", "eu", &[CREATE])
    }
}

#[tokio::test]
async fn a_seat_whose_registration_has_no_credit_is_passed_over() {
    let seats = LocalSeats::new();
    let (sender, _deliveries) = mpsc::channel(4);
    let [spent, credited, _] = three_ids_in_order();
    let _spent = seats.enrol(
        terms_granted(spent, &UnpromisedCredits::granted(0)),
        sender.clone(),
    );
    let _credited = seats.enrol(
        terms_granted(credited, &UnpromisedCredits::granted(1)),
        sender,
    );

    assert_eq!(picked(&seats, CREATE, "eu"), Some(credited));
    assert_eq!(
        picked(&seats, CREATE, "eu"),
        Some(credited),
        "the seat with no credit is passed over again, and the credit dropped back"
    );
}

#[tokio::test]
async fn a_reserved_seat_holds_its_registrations_credit_until_it_drops_unused() {
    let seats = LocalSeats::new();
    let (sender, _deliveries) = mpsc::channel(4);
    let credits = UnpromisedCredits::granted(1);
    let _enrolment = seats.enrol(terms_granted(RegId::generate(), &credits), sender);

    let reserved = seats
        .reserve(&op(CREATE), &group("eu"))
        .expect("the seat has room and a credit");
    assert_eq!(credits.get(), 0);
    assert!(
        seats.reserve(&op(CREATE), &group("eu")).is_none(),
        "the one credit is held for the invocation the reservation is for"
    );

    drop(reserved);
    assert_eq!(credits.get(), 1);
}

#[tokio::test]
async fn a_seat_that_delivered_spent_its_credit() {
    let seats = LocalSeats::new();
    let (sender, mut deliveries) = mpsc::channel(4);
    let credits = UnpromisedCredits::granted(1);
    let _enrolment = seats.enrol(terms_granted(RegId::generate(), &credits), sender);
    let call_id = CallId::generate();

    seats
        .reserve(&op(CREATE), &group("eu"))
        .expect("the seat has room and a credit")
        .deliver(invocation(call_id))
        .expect("the Session reads its deliveries");

    assert_eq!(
        deliveries
            .recv()
            .await
            .map(|delivery| delivery.invocation.attempt_ref.call_id),
        Some(call_id)
    );
    assert_eq!(credits.get(), 0);
}

#[tokio::test]
async fn a_seat_without_room_keeps_its_credit() {
    let seats = LocalSeats::new();
    let (sender, _deliveries) = mpsc::channel(1);
    let credits = UnpromisedCredits::granted(2);
    let _enrolment = seats.enrol(terms_granted(RegId::generate(), &credits), sender);
    let _first = seats
        .reserve(&op(CREATE), &group("eu"))
        .expect("the seat has room and a credit");

    assert!(seats.reserve(&op(CREATE), &group("eu")).is_none());
    assert_eq!(credits.get(), 1);
}

#[tokio::test]
async fn a_credit_given_back_once_the_credits_stopped_is_not_taken_again() {
    let seats = LocalSeats::new();
    let (sender, _deliveries) = mpsc::channel(4);
    let credits = UnpromisedCredits::granted(1);
    let _enrolment = seats.enrol(terms_granted(RegId::generate(), &credits), sender);
    let reserved = seats
        .reserve(&op(CREATE), &group("eu"))
        .expect("the seat has room and a credit");

    credits.stop();
    drop(reserved);

    assert_eq!(credits.get(), 0);
    assert!(seats.reserve(&op(CREATE), &group("eu")).is_none());
}

fn given_back(credits: &UnpromisedCredits) -> bool {
    let mut context = Context::from_waker(Waker::noop());
    credits.poll_given_back(&mut context).is_ready()
}

#[tokio::test]
async fn a_credit_a_reservation_gives_back_is_told_once_and_a_spent_one_never() {
    let seats = LocalSeats::new();
    let (sender, _deliveries) = mpsc::channel(4);
    let credits = UnpromisedCredits::granted(2);
    let _enrolment = seats.enrol(terms_granted(RegId::generate(), &credits), sender);
    assert!(!given_back(&credits));

    seats
        .reserve(&op(CREATE), &group("eu"))
        .expect("the seat has room and a credit")
        .deliver(invocation(CallId::generate()))
        .expect("the Session reads its deliveries");
    assert!(!given_back(&credits), "a delivery spent its credit");

    drop(seats.reserve(&op(CREATE), &group("eu")));
    assert!(given_back(&credits));
    assert!(!given_back(&credits), "told once");
}

#[tokio::test]
async fn a_credit_given_back_once_the_credits_stopped_is_not_told() {
    let seats = LocalSeats::new();
    let (sender, _deliveries) = mpsc::channel(4);
    let credits = UnpromisedCredits::granted(1);
    let _enrolment = seats.enrol(terms_granted(RegId::generate(), &credits), sender);
    let reserved = seats.reserve(&op(CREATE), &group("eu"));

    credits.stop();
    drop(reserved);

    assert!(!given_back(&credits));
}

fn refused(no_seat: u64, no_room: u64, no_credit: u64) -> SeatRefusals {
    SeatRefusals {
        no_seat,
        no_room,
        no_credit,
    }
}

#[tokio::test]
async fn a_reservation_that_found_a_seat_counts_no_refusal() {
    let seats = LocalSeats::new();
    let (sender, _deliveries) = mpsc::channel(4);
    let _enrolment = seats.enrol(terms(RegId::generate(), "s-1", "eu", &[CREATE]), sender);

    let seat = seats.reserve(&op(CREATE), &group("eu"));

    assert!(seat.is_some());
    assert_eq!(seats.refusals(), refused(0, 0, 0));
}

#[tokio::test]
async fn a_refusal_for_want_of_a_seat_of_the_op_and_group_is_counted_as_no_seat() {
    let seats = LocalSeats::new();
    assert_eq!(picked(&seats, CREATE, "eu"), None, "nothing is enrolled");
    let (sender, _deliveries) = mpsc::channel(4);
    let _enrolment = seats.enrol(terms(RegId::generate(), "s-1", "eu", &[CREATE]), sender);
    assert_eq!(picked(&seats, CANCEL, "eu"), None, "another op");
    assert_eq!(picked(&seats, CREATE, "us"), None, "another group");

    assert_eq!(seats.refusals(), refused(3, 0, 0));
}

#[tokio::test]
async fn a_refusal_where_every_seat_is_full_or_closed_is_counted_as_no_room() {
    let seats = LocalSeats::new();
    let [full, closed, _] = three_ids_in_order();
    let (full_sender, _full_deliveries) = mpsc::channel(1);
    let (closed_sender, closed_deliveries) = mpsc::channel(4);
    let _full = seats.enrol(terms(full, "s-1", "eu", &[CREATE]), full_sender);
    let _closed = seats.enrol(terms(closed, "s-1", "eu", &[CREATE]), closed_sender);
    drop(closed_deliveries);
    let held = seats
        .reserve(&op(CREATE), &group("eu"))
        .expect("the full seat has room for one");

    assert_eq!(picked(&seats, CREATE, "eu"), None);

    assert_eq!(seats.refusals(), refused(0, 1, 0));
    drop(held);
}

#[tokio::test]
async fn a_refusal_where_a_seat_has_room_and_its_registration_no_credit_is_counted_as_no_credit() {
    let seats = LocalSeats::new();
    let (sender, _deliveries) = mpsc::channel(4);
    let _spent = seats.enrol(
        terms_granted(RegId::generate(), &UnpromisedCredits::granted(0)),
        sender,
    );

    assert_eq!(picked(&seats, CREATE, "eu"), None);

    assert_eq!(seats.refusals(), refused(0, 0, 1));
}

#[tokio::test]
async fn a_refusal_is_one_reason_and_the_credit_wins_over_a_full_seat_beside_it() {
    let seats = LocalSeats::new();
    let [full, spent, _] = three_ids_in_order();
    let (full_sender, _full_deliveries) = mpsc::channel(1);
    let (spent_sender, _spent_deliveries) = mpsc::channel(4);
    let _full = seats.enrol(terms(full, "s-1", "eu", &[CREATE]), full_sender);
    let _spent = seats.enrol(
        terms_granted(spent, &UnpromisedCredits::granted(0)),
        spent_sender,
    );
    let held = seats
        .reserve(&op(CREATE), &group("eu"))
        .expect("the full seat has room for one");
    drop(held);
    let _filled = seats
        .reserve(&op(CREATE), &group("eu"))
        .expect("the room is back");

    assert_eq!(picked(&seats, CREATE, "eu"), None);

    assert_eq!(seats.refusals(), refused(0, 0, 1));
}

#[tokio::test]
async fn refusals_add_up_across_reservations() {
    let seats = LocalSeats::new();
    for _ in 0..4 {
        assert_eq!(picked(&seats, CREATE, "eu"), None);
    }
    let (sender, _deliveries) = mpsc::channel(4);
    let _spent = seats.enrol(
        terms_granted(RegId::generate(), &UnpromisedCredits::granted(0)),
        sender,
    );
    for _ in 0..2 {
        assert_eq!(picked(&seats, CREATE, "eu"), None);
    }

    assert_eq!(seats.refusals(), refused(4, 0, 2));
}

#[tokio::test]
async fn a_refusal_is_counted_for_the_credit_even_where_the_first_seat_it_visits_is_the_full_one() {
    let seats = LocalSeats::new();
    let [full, spent, picker] = three_ids_in_order();
    let (full_sender, _full_deliveries) = mpsc::channel(1);
    let (spent_sender, _spent_deliveries) = mpsc::channel(4);
    let (picker_sender, picker_deliveries) = mpsc::channel(4);
    let _full = seats.enrol(terms(full, "s-1", "eu", &[CREATE]), full_sender);
    let _spent = seats.enrol(
        terms_granted(spent, &UnpromisedCredits::granted(0)),
        spent_sender,
    );
    let _picker = seats.enrol(terms(picker, "s-1", "eu", &[CREATE]), picker_sender);
    let _fills_the_first = seats
        .reserve(&op(CREATE), &group("eu"))
        .expect("the first seat has room for one");
    let on_the_last = seats
        .reserve(&op(CREATE), &group("eu"))
        .expect("the turn passes the seat without credit to the last");
    drop(on_the_last);
    drop(picker_deliveries);

    assert_eq!(
        picked(&seats, CREATE, "eu"),
        None,
        "the turn now starts at the full seat, then the seat without credit, then the closed one"
    );

    assert_eq!(seats.refusals(), refused(0, 0, 1));
}
