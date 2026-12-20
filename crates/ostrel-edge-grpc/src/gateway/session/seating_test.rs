use ostrel_core::local_seats::ReservedSeat;
use ostrel_core::responders::{Invocation, LeaseState, Registered as Registration};
use ostrel_gateway_proto::identifiers::{AttemptRef, CallId, GroupName, OpId, RegId};
use ostrel_gateway_proto::ostrel::gateway::v1 as wire;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    Deregister, GrantInvocations, Heartbeat, session_client_frame::Frame as Client,
    session_server_frame::Frame as Server,
};

use super::LOCAL_DELIVERIES_PARKED;
use crate::gateway::session::frames::{drained, go_away, wire_attempt};
use crate::gateway::test_support::{
    FakeNode, ResponderSession, attempt_of, hello, hello_listing, hello_resuming,
    invocation as claimed, open_session, reg_id, register, registered as registration,
    registered_with_room_for, responder_instance, session_frame, spent_token,
};

const ORDERS_OP: &str = "acme.orders.v1.Orders/Create";
const BILLING_OP: &str = "acme.billing.v1.Invoices/Issue";

fn orders_op() -> OpId {
    ORDERS_OP.parse().expect("an op id")
}

fn orders() -> GroupName {
    "orders".parse().expect("a group name")
}

fn billing_reg_id() -> RegId {
    "r_0192f8a4-7b3c-7d2e-9f10-aabbccddeeff"
        .parse()
        .expect("a registration id")
}

fn billing_registered() -> Registration {
    Registration {
        reg_id: billing_reg_id(),
        group: "billing".parse().expect("a group name"),
        ops: vec![BILLING_OP.parse().expect("an op id")],
        ..registration()
    }
}

fn billing_register() -> wire::Register {
    wire::Register {
        reg_ref: "the-billing".to_owned(),
        group: "billing".to_owned(),
        ops: vec![BILLING_OP.to_owned()],
        ..register()
    }
}

fn billing_invocation(attempt: AttemptRef) -> Invocation {
    Invocation {
        op: BILLING_OP.parse().expect("an op id"),
        ..claimed(attempt)
    }
}

fn grant(credits: u32) -> wire::SessionClientFrame {
    session_frame(Client::Grant(GrantInvocations {
        reg_id: reg_id().to_string(),
        n: credits,
    }))
}

async fn registered_session(node: &FakeNode) -> ResponderSession {
    node.will_register(Ok(registration()));
    let mut session = open_session(node, hello(), &[]).await;
    session.welcome().await;
    session
        .send(session_frame(Client::Register(register())))
        .await;
    assert!(matches!(
        session.next_frame().await.frame,
        Some(Server::Registered(_))
    ));
    session
}

/// Reads the answer to a heartbeat, which the Session writes after every frame sent before it was handled.
async fn after_every_frame_sent_so_far(session: &mut ResponderSession) -> wire::HeartbeatAck {
    session
        .send(session_frame(Client::Heartbeat(Heartbeat {
            in_flight: Vec::new(),
        })))
        .await;
    let Some(Server::HeartbeatAck(ack)) = session.next_frame().await.frame else {
        panic!("a heartbeat ack");
    };
    ack
}

/// Grants the registration `credits` and waits for the claim the grant makes to be booked, after which what the
/// registration holds is the seat's to take.
async fn granted(node: &FakeNode, session: &ResponderSession, frame: wire::SessionClientFrame) {
    let booked = node.asked().booked_claims;
    session.send(frame).await;
    node.until_claims_booked(booked + 1).await;
}

fn reserve_orders(node: &FakeNode) -> Option<ReservedSeat> {
    node.seats().reserve(&orders_op(), &orders())
}

fn invocation_of(frame: wire::SessionServerFrame) -> wire::Invocation {
    let Some(Server::Invocation(invocation)) = frame.frame else {
        panic!("an invocation frame");
    };
    invocation
}

#[tokio::test(start_paused = true)]
async fn a_registration_a_session_holds_has_a_seat_in_the_nodes_hub() {
    let node = FakeNode::new();
    let session = registered_session(&node).await;
    granted(&node, &session, grant(1)).await;

    let seat = reserve_orders(&node).expect("the registration took a seat");

    assert_eq!(seat.reg_id(), reg_id());
    assert_eq!(*seat.session_id(), responder_instance().session_id);
    drop(session);
}

#[tokio::test(start_paused = true)]
async fn a_seat_serves_the_group_and_the_ops_of_its_registration_and_no_others() {
    let node = FakeNode::new();
    let session = registered_session(&node).await;
    granted(&node, &session, grant(1)).await;

    assert!(
        reserve_orders(&node).is_some(),
        "the op of the registration, in its group, finds the seat"
    );
    assert!(
        node.seats()
            .reserve(&BILLING_OP.parse().expect("an op id"), &orders())
            .is_none(),
        "no registration serves that op"
    );
    assert!(
        node.seats()
            .reserve(&orders_op(), &"billing".parse().expect("a group name"))
            .is_none(),
        "no registration of that group serves the op"
    );
}

#[tokio::test(start_paused = true)]
async fn a_registration_the_node_refused_takes_no_seat() {
    let node = FakeNode::new();
    node.will_register(Err(ostrel_core::responders::RegisterError::Refused(
        ostrel_core::responders::RegisterRefused::NoOps,
    )));
    let mut session = open_session(&node, hello(), &[]).await;
    session.welcome().await;
    session
        .send(session_frame(Client::Register(register())))
        .await;
    assert!(matches!(
        session.next_frame().await.frame,
        Some(Server::RegisterFailed(_))
    ));

    assert!(reserve_orders(&node).is_none());
}

#[tokio::test(start_paused = true)]
async fn an_invocation_the_node_claimed_for_a_seat_is_sent_to_the_responder_with_the_registration_it_is_for()
 {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    let mut session = registered_session(&node).await;
    granted(&node, &session, grant(1)).await;
    let seat = reserve_orders(&node).expect("the registration took a seat");

    seat.deliver(claimed(attempt.clone()))
        .expect("the Session reads its deliveries");

    let delivered = invocation_of(session.next_frame().await);
    assert_eq!(delivered.r#ref, Some(wire_attempt(&attempt)));
    assert_eq!(delivered.reg_id, reg_id().to_string());
    assert_eq!(
        node.asked().opened,
        vec![attempt.call_id],
        "it is opened as any claimed invocation is"
    );
    assert_eq!(
        claims_asked_for(&node),
        vec![1],
        "the Session made no claim of its own beside the one of the grant"
    );
}

#[tokio::test(start_paused = true)]
async fn an_invocation_a_seat_took_spends_a_credit_of_its_registration() {
    let node = FakeNode::new();
    let mut session = registered_session(&node).await;
    granted(&node, &session, grant(2)).await;
    let seat = reserve_orders(&node).expect("the registration took a seat");

    seat.deliver(claimed(attempt_of(CallId::generate())))
        .expect("the Session reads its deliveries");
    invocation_of(session.next_frame().await);
    after_every_frame_sent_so_far(&mut session).await;

    assert_eq!(
        node.asked().advertised.last(),
        Some(&vec![(reg_id(), 1)]),
        "of the two credits granted, one is spent"
    );
}

#[tokio::test(start_paused = true)]
async fn an_attempt_a_seat_took_is_one_the_session_holds_and_its_heartbeat_reports() {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    let mut session = registered_session(&node).await;
    granted(&node, &session, grant(1)).await;
    reserve_orders(&node)
        .expect("the registration took a seat")
        .deliver(claimed(attempt.clone()))
        .expect("the Session reads its deliveries");
    invocation_of(session.next_frame().await);

    session
        .send(session_frame(Client::Heartbeat(Heartbeat {
            in_flight: vec![wire::AttemptHeartbeat {
                r#ref: Some(wire_attempt(&attempt)),
                progress: None,
            }],
        })))
        .await;
    let Some(Server::HeartbeatAck(_)) = session.next_frame().await.frame else {
        panic!("a heartbeat ack");
    };

    assert_eq!(node.asked().rebound.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn each_registration_of_a_session_has_its_own_seat() {
    let node = FakeNode::new();
    node.will_register(Ok(registration()))
        .will_register(Ok(billing_registered()));
    let mut session = open_session(&node, hello(), &[]).await;
    session.welcome().await;
    session
        .send(session_frame(Client::Register(register())))
        .await;
    session
        .send(session_frame(Client::Register(billing_register())))
        .await;
    session.next_frame().await;
    session.next_frame().await;
    granted(&node, &session, grant(1)).await;
    granted(
        &node,
        &session,
        session_frame(Client::Grant(GrantInvocations {
            reg_id: billing_reg_id().to_string(),
            n: 1,
        })),
    )
    .await;
    let attempt = attempt_of(CallId::generate());

    let seat = node
        .seats()
        .reserve(
            &BILLING_OP.parse().expect("an op id"),
            &"billing".parse().expect("a group name"),
        )
        .expect("the billing registration took a seat");
    assert_eq!(seat.reg_id(), billing_reg_id());
    seat.deliver(billing_invocation(attempt))
        .expect("the Session reads its deliveries");

    let delivered = invocation_of(session.next_frame().await);
    assert_eq!(delivered.reg_id, billing_reg_id().to_string());
    assert!(reserve_orders(&node).is_some());
}

#[tokio::test(start_paused = true)]
async fn a_registration_a_resume_re_bound_takes_a_seat() {
    let node = FakeNode::new();
    node.will_resume(Ok(ostrel_core::responders::Resumed {
        registrations: vec![Ok(registration())],
        attempts: Vec::new(),
    }));
    let mut session = open_session(
        &node,
        hello_resuming(wire::Resume {
            previous_session_id: "s_before".to_owned(),
            registrations: vec![register()],
            in_flight: Vec::new(),
        }),
        &[],
    )
    .await;
    session.welcome().await;
    assert!(matches!(
        session.next_frame().await.frame,
        Some(Server::Registered(_))
    ));
    granted(&node, &session, grant(1)).await;

    let seat = reserve_orders(&node).expect("the re-bound registration took a seat");

    assert_eq!(seat.reg_id(), reg_id());
}

#[tokio::test(start_paused = true)]
async fn a_registration_a_responder_gave_up_leaves_its_seat_while_the_session_goes_on() {
    let node = FakeNode::new();
    let mut session = registered_session(&node).await;
    granted(&node, &session, grant(1)).await;
    assert!(
        reserve_orders(&node).is_some(),
        "the seat is there before the registration is given up"
    );
    session
        .send(session_frame(Client::Deregister(Deregister {
            reg_id: reg_id().to_string(),
        })))
        .await;
    after_every_frame_sent_so_far(&mut session).await;

    assert_eq!(node.asked().deregistered, vec![reg_id()]);
    assert!(reserve_orders(&node).is_none());
}

#[tokio::test(start_paused = true)]
async fn a_registration_a_responder_gave_up_leaves_its_seat_though_the_node_could_not_remove_it() {
    let node = FakeNode::new();
    node.will_deregister(Err(ostrel_core::responders::RegistrationError::Backend(
        ostrel_core::responders::BackendError::Conflict {
            detail: "the registration is held by another session".to_owned(),
        },
    )));
    let mut session = registered_session(&node).await;
    granted(&node, &session, grant(1)).await;
    assert!(
        reserve_orders(&node).is_some(),
        "the seat is there before the registration is given up"
    );
    session
        .send(session_frame(Client::Deregister(Deregister {
            reg_id: reg_id().to_string(),
        })))
        .await;
    after_every_frame_sent_so_far(&mut session).await;

    assert_eq!(node.asked().deregistered, vec![reg_id()]);
    assert!(
        reserve_orders(&node).is_none(),
        "the registration is still held, and no call is claimed for what its responder gave up"
    );
}

#[tokio::test(start_paused = true)]
async fn a_registration_whose_lease_the_backend_lost_leaves_its_seat() {
    let node = FakeNode::new();
    node.will_renew(Ok(vec![(reg_id(), LeaseState::Gone)]));
    let mut session = registered_session(&node).await;
    granted(&node, &session, grant(1)).await;
    assert!(
        reserve_orders(&node).is_some(),
        "the seat is there before the lease is lost"
    );

    after_every_frame_sent_so_far(&mut session).await;

    assert!(reserve_orders(&node).is_none());
}

#[tokio::test(start_paused = true)]
async fn a_responder_that_drains_leaves_its_seats_so_that_nothing_is_claimed_for_it_any_more() {
    let node = FakeNode::new();
    let mut session = registered_session(&node).await;
    granted(&node, &session, grant(1)).await;
    assert!(
        reserve_orders(&node).is_some(),
        "the seat is there before the responder drains"
    );
    session
        .send(session_frame(Client::Drain(wire::Drain {})))
        .await;
    after_every_frame_sent_so_far(&mut session).await;

    assert!(reserve_orders(&node).is_none());
}

#[tokio::test(start_paused = true)]
async fn the_seats_of_a_session_that_ended_are_gone() {
    let node = FakeNode::new();
    let mut session = registered_session(&node).await;
    granted(&node, &session, grant(1)).await;
    assert!(
        reserve_orders(&node).is_some(),
        "the seat is there while the session is open"
    );
    session.hang_up();
    assert!(session.ended().await);

    assert!(reserve_orders(&node).is_none());
}

#[tokio::test(start_paused = true)]
async fn a_seat_takes_no_more_claims_than_its_session_has_room_to_read() {
    let node = FakeNode::new();
    let credits = u32::try_from(LOCAL_DELIVERIES_PARKED + 1).expect("a few credits");
    node.will_register(Ok(registered_with_room_for(credits)));
    let mut session = open_session(&node, hello(), &[]).await;
    session.welcome().await;
    session
        .send(session_frame(Client::Register(register())))
        .await;
    assert!(matches!(
        session.next_frame().await.frame,
        Some(Server::Registered(_))
    ));
    granted(&node, &session, grant(credits)).await;
    let mut held = Vec::new();
    for _ in 0..LOCAL_DELIVERIES_PARKED {
        held.push(reserve_orders(&node).expect("the channel has room"));
    }

    assert!(
        reserve_orders(&node).is_none(),
        "no invocation is claimed for a seat that has no room for it"
    );
    drop(held.pop());
    assert!(
        reserve_orders(&node).is_some(),
        "a slot given back is room again"
    );
}

#[tokio::test(start_paused = true)]
async fn a_slot_reserved_before_the_registration_was_given_up_still_delivers_its_invocation() {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    let mut session = registered_session(&node).await;
    granted(&node, &session, grant(1)).await;
    let seat = reserve_orders(&node).expect("the registration took a seat");
    session
        .send(session_frame(Client::Deregister(Deregister {
            reg_id: reg_id().to_string(),
        })))
        .await;
    after_every_frame_sent_so_far(&mut session).await;

    seat.deliver(claimed(attempt.clone()))
        .expect("the Session still reads its deliveries");

    let delivered = invocation_of(session.next_frame().await);
    assert_eq!(delivered.r#ref, Some(wire_attempt(&attempt)));
}

/// Lets the Session read everything sent so far and wait again.
async fn until_the_session_waits() {
    tokio::time::sleep(std::time::Duration::from_nanos(1)).await;
}

async fn acknowledging_session(node: &FakeNode) -> ResponderSession {
    node.will_register(Ok(registration()));
    let mut session = open_session(node, hello_listing(&["drain_ack", "resume"]), &[]).await;
    session.welcome().await;
    session
        .send(session_frame(Client::Register(register())))
        .await;
    assert!(matches!(
        session.next_frame().await.frame,
        Some(Server::Registered(_))
    ));
    session
}

#[tokio::test(start_paused = true)]
async fn a_slot_reserved_before_the_responder_drained_delivers_its_invocation_before_drained() {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    let mut session = acknowledging_session(&node).await;
    granted(&node, &session, grant(1)).await;
    let seat = reserve_orders(&node).expect("the registration took a seat");
    session
        .send(session_frame(Client::Drain(wire::Drain {})))
        .await;
    session
        .send(session_frame(Client::Heartbeat(Heartbeat {
            in_flight: Vec::new(),
        })))
        .await;
    assert!(
        matches!(
            session.next_frame().await.frame,
            Some(Server::HeartbeatAck(_))
        ),
        "nothing is drained while a claim is on its way to the Session"
    );

    seat.deliver(claimed(attempt.clone()))
        .expect("the Session still reads its deliveries");

    assert_eq!(
        invocation_of(session.next_frame().await).r#ref,
        Some(wire_attempt(&attempt))
    );
    assert_eq!(session.next_frame().await, drained());
}

#[tokio::test(start_paused = true)]
async fn a_slot_reserved_before_the_responder_stopped_sending_delivers_its_invocation() {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    let mut session = registered_session(&node).await;
    granted(&node, &session, grant(1)).await;
    let seat = reserve_orders(&node).expect("the registration took a seat");
    session.hang_up();
    until_the_session_waits().await;

    seat.deliver(claimed(attempt.clone()))
        .expect("the Session still reads its deliveries");

    assert_eq!(
        invocation_of(session.next_frame().await).r#ref,
        Some(wire_attempt(&attempt)),
        "a claim the node made for the Session is handed over, not left to its lease"
    );
    assert!(session.ended().await);
}

#[tokio::test(start_paused = true)]
async fn a_slot_reserved_before_the_node_drained_delivers_its_invocation_before_go_away() {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    let mut session = registered_session(&node).await;
    granted(&node, &session, grant(1)).await;
    let seat = reserve_orders(&node).expect("the registration took a seat");
    node.drain();
    until_the_session_waits().await;

    seat.deliver(claimed(attempt.clone()))
        .expect("the Session still reads its deliveries");

    assert_eq!(
        invocation_of(session.next_frame().await).r#ref,
        Some(wire_attempt(&attempt))
    );
    assert_eq!(session.next_frame().await, go_away());
    assert!(session.ended().await);
}

#[tokio::test(start_paused = true)]
async fn a_session_whose_token_ran_out_gives_up_its_seats_while_it_waits_for_a_slot_it_reserved() {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_renew_token(Ok(spent_token()));
    let mut session = registered_session(&node).await;
    granted(&node, &session, grant(1)).await;
    let seat = reserve_orders(&node).expect("the registration took a seat");
    session
        .send(session_frame(Client::Reauth(wire::ReAuth {
            access_token: "a-token-that-is-spent".to_owned(),
        })))
        .await;
    assert!(matches!(
        session.next_frame().await.frame,
        Some(Server::ReauthOk(_))
    ));
    until_the_session_waits().await;

    assert!(
        reserve_orders(&node).is_none(),
        "no further call is claimed for a Session that is closing"
    );
    seat.deliver(claimed(attempt.clone()))
        .expect("the Session still reads its deliveries");
    assert_eq!(
        invocation_of(session.next_frame().await).r#ref,
        Some(wire_attempt(&attempt))
    );
    let closed = session.closed().await;
    assert_eq!(
        (closed.code(), closed.message()),
        (
            tonic::Code::Unauthenticated,
            "the session is no longer authenticated"
        )
    );
}

#[tokio::test(start_paused = true)]
async fn a_slot_given_back_unused_lets_a_session_that_stopped_sending_end() {
    let node = FakeNode::new();
    let mut session = registered_session(&node).await;
    granted(&node, &session, grant(1)).await;
    let seat = reserve_orders(&node).expect("the registration took a seat");
    session.hang_up();
    until_the_session_waits().await;

    drop(seat);

    let ended = tokio::time::timeout(std::time::Duration::from_mins(5), session.ended()).await;
    assert_eq!(
        ended,
        Ok(true),
        "the call the node declined to claim leaves the Session nothing to wait for"
    );
}

#[tokio::test(start_paused = true)]
async fn a_slot_given_back_unused_lets_a_responder_that_drained_be_told_drained() {
    let node = FakeNode::new();
    let mut session = acknowledging_session(&node).await;
    granted(&node, &session, grant(1)).await;
    let seat = reserve_orders(&node).expect("the registration took a seat");
    session
        .send(session_frame(Client::Drain(wire::Drain {})))
        .await;
    until_the_session_waits().await;

    drop(seat);

    assert_eq!(session.next_frame().await, drained());
}

#[tokio::test(start_paused = true)]
async fn a_session_whose_token_ran_out_takes_no_more_claims_while_a_step_is_still_in_flight() {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    node.will_claim(Ok(vec![claimed(attempt.clone())]))
        .will_renew_token(Ok(spent_token()));
    let claims = node.will_hold_the_claims();
    let mut session = registered_session(&node).await;
    session.send(grant(1)).await;
    node.until_claims_asking(1).await;
    session.send(grant(1)).await;
    session
        .send(session_frame(Client::Reauth(wire::ReAuth {
            access_token: "a-token-that-is-spent".to_owned(),
        })))
        .await;
    assert!(matches!(
        session.next_frame().await.frame,
        Some(Server::ReauthOk(_))
    ));
    until_the_session_waits().await;

    assert!(
        reserve_orders(&node).is_none(),
        "no further call is claimed for a Session that is closing"
    );
    claims.open_one();
    assert_eq!(
        invocation_of(session.next_frame().await).r#ref,
        Some(wire_attempt(&attempt))
    );
}

/// The largest number of invocations each claim the Session began asked the Backend for, in order.
fn claims_asked_for(node: &FakeNode) -> Vec<u32> {
    node.asked()
        .claims
        .iter()
        .filter_map(|(_reg_id, pending)| pending.as_ref().map(|pending| pending.max.get()))
        .collect()
}

#[tokio::test(start_paused = true)]
async fn a_seat_of_a_registration_the_responder_granted_no_credit_takes_no_claim() {
    let node = FakeNode::new();
    let mut session = registered_session(&node).await;
    after_every_frame_sent_so_far(&mut session).await;

    assert!(
        reserve_orders(&node).is_none(),
        "an invocation claimed for the seat would reach a responder that granted no credit for it"
    );
}

#[tokio::test(start_paused = true)]
async fn a_seat_takes_no_credit_that_a_claim_in_flight_asked_for() {
    let node = FakeNode::new();
    let _claims = node.will_hold_the_claims();
    let session = registered_session(&node).await;
    session.send(grant(2)).await;
    node.until_claims_asking(1).await;
    assert_eq!(claims_asked_for(&node), vec![2]);

    assert!(
        reserve_orders(&node).is_none(),
        "the claim in flight may take both credits, so an invocation claimed for the seat would be a third"
    );
}

#[tokio::test(start_paused = true)]
async fn a_claim_asks_for_no_credit_that_a_seat_took_for_an_invocation_on_its_way() {
    let node = FakeNode::new();
    let claims = node.will_hold_the_claims();
    let mut session = registered_session(&node).await;
    session.send(grant(1)).await;
    node.until_claims_asking(1).await;
    session.send(grant(1)).await;
    after_every_frame_sent_so_far(&mut session).await;
    let _on_its_way =
        reserve_orders(&node).expect("the credit granted after the claim began is free");

    claims.open_one();
    node.until_claims_asking(2).await;

    assert_eq!(
        claims_asked_for(&node),
        vec![1, 1],
        "of the two credits, the seat holds one for the invocation on its way"
    );
}

#[tokio::test(start_paused = true)]
async fn a_credit_a_seat_took_for_a_call_it_did_not_claim_is_claimed_with_again() {
    let node = FakeNode::new();
    let claims = node.will_hold_the_claims();
    let mut session = registered_session(&node).await;
    session.send(grant(1)).await;
    node.until_claims_asking(1).await;
    session.send(grant(1)).await;
    after_every_frame_sent_so_far(&mut session).await;
    let declined = reserve_orders(&node).expect("the credit granted after the claim began is free");

    drop(declined);
    claims.open_one();
    node.until_claims_asking(2).await;

    assert_eq!(claims_asked_for(&node), vec![1, 2]);
}

/// A reservation of the first registration outlives its deregister and a register that takes the same `reg_id`
/// again: the invocation it delivers was claimed with a credit of the registration that is gone, so it spends one
/// of the credits the responder granted the new one, and the Session holds and advertises one fewer.
#[tokio::test(start_paused = true)]
async fn an_invocation_a_seat_took_before_its_registration_was_taken_again_spends_a_credit_of_the_new_one()
 {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    let mut session = registered_session(&node).await;
    granted(&node, &session, grant(1)).await;
    let seat = reserve_orders(&node).expect("the registration took a seat");
    session
        .send(session_frame(Client::Deregister(Deregister {
            reg_id: reg_id().to_string(),
        })))
        .await;
    node.will_register(Ok(registration()));
    session
        .send(session_frame(Client::Register(register())))
        .await;
    assert!(matches!(
        session.next_frame().await.frame,
        Some(Server::Registered(_))
    ));
    granted(&node, &session, grant(2)).await;

    seat.deliver(claimed(attempt.clone()))
        .expect("the Session still reads its deliveries");
    assert_eq!(
        invocation_of(session.next_frame().await).r#ref,
        Some(wire_attempt(&attempt))
    );
    after_every_frame_sent_so_far(&mut session).await;

    assert_eq!(
        node.asked().advertised.last(),
        Some(&vec![(reg_id(), 1)]),
        "of the two credits granted to the registration taken again, the invocation spent one"
    );
}

/// As above, but the responder grants the registration taken again nothing: the invocation the old seat took has no
/// credit to spend, and the Session sends it to no one. The heartbeat's ack, written after the delivery was read,
/// is the first frame the responder gets.
#[tokio::test(start_paused = true)]
async fn an_invocation_a_seat_took_before_its_registration_was_taken_again_is_not_sent_where_the_new_one_has_no_credit()
 {
    let node = FakeNode::new();
    let attempt = attempt_of(CallId::generate());
    let mut session = registered_session(&node).await;
    granted(&node, &session, grant(1)).await;
    let seat = reserve_orders(&node).expect("the registration took a seat");
    session
        .send(session_frame(Client::Deregister(Deregister {
            reg_id: reg_id().to_string(),
        })))
        .await;
    node.will_register(Ok(registration()));
    session
        .send(session_frame(Client::Register(register())))
        .await;
    assert!(matches!(
        session.next_frame().await.frame,
        Some(Server::Registered(_))
    ));

    seat.deliver(claimed(attempt))
        .expect("the Session still reads its deliveries");
    session
        .send(session_frame(Client::Heartbeat(Heartbeat {
            in_flight: Vec::new(),
        })))
        .await;

    let first = session.next_frame().await.frame;
    assert!(
        matches!(first, Some(Server::HeartbeatAck(_))),
        "nothing was to be sent before the ack: {first:?}"
    );
    assert_eq!(node.asked().advertised.last(), Some(&vec![(reg_id(), 0)]));
}
