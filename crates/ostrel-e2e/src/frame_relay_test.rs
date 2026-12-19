use ostrel_gateway_proto::ostrel::gateway::v1::{
    Accepted, AttachClientFrame, AttachHeader, BranchResult, CallHeader, CancelCall,
    CancelInvocation, Credits, Detach, Final, HalfClose, Hello, InvokeClientFrame,
    InvokeServerFrame, Item, Keepalive, Moved, Progress, ResultAck, SessionClientFrame,
    SessionServerFrame, Welcome, attach_client_frame, invoke_client_frame, invoke_server_frame,
    session_client_frame, session_server_frame,
};

use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

use super::*;

const WHAT: Key = (Rpc::Invoke, Direction::ToNode, "Header");

fn state() -> State {
    State::new(Vec::new())
}

#[test]
fn a_frame_is_counted_under_its_rpc_its_direction_and_its_kind() {
    let state = state();

    assert_eq!(state.observe(WHAT.0, WHAT.1, WHAT.2), Verdict::Forward);
    assert_eq!(state.observe(WHAT.0, WHAT.1, WHAT.2), Verdict::Forward);
    assert_eq!(
        state.observe(Rpc::Invoke, Direction::ToNode, "Detach"),
        Verdict::Forward
    );

    assert_eq!(state.seen(WHAT.0, WHAT.1, WHAT.2), 2);
    assert_eq!(state.seen(Rpc::Invoke, Direction::ToNode, "Detach"), 1);
    assert_eq!(state.seen(Rpc::Invoke, Direction::ToClient, "Final"), 0);
    assert_eq!(state.swallowed(WHAT.0, WHAT.1, WHAT.2), 0);
}

#[test]
fn an_armed_swallow_drops_exactly_the_next_frame_of_its_kind_and_forwards_the_one_after() {
    let state = state();
    state
        .swallow_next(WHAT.0, WHAT.1, WHAT.2)
        .expect("a header is a kind of the caller stream");

    assert_eq!(state.observe(WHAT.0, WHAT.1, WHAT.2), Verdict::Swallow);
    assert_eq!(state.observe(WHAT.0, WHAT.1, WHAT.2), Verdict::Forward);

    assert_eq!(state.seen(WHAT.0, WHAT.1, WHAT.2), 2);
    assert_eq!(state.swallowed(WHAT.0, WHAT.1, WHAT.2), 1);
}

#[test]
fn an_armed_swallow_leaves_other_kinds_directions_and_rpcs_alone() {
    let state = state();
    state
        .swallow_next(WHAT.0, WHAT.1, WHAT.2)
        .expect("a header is a kind of the caller stream");

    assert_eq!(
        state.observe(Rpc::Invoke, Direction::ToNode, "Detach"),
        Verdict::Forward
    );
    assert_eq!(
        state.observe(Rpc::Attach, Direction::ToNode, "Header"),
        Verdict::Forward
    );
    assert_eq!(
        state.observe(Rpc::Invoke, Direction::ToClient, "Accepted"),
        Verdict::Forward
    );
    assert_eq!(state.swallowed(WHAT.0, WHAT.1, WHAT.2), 0);
    assert_eq!(state.observe(WHAT.0, WHAT.1, WHAT.2), Verdict::Swallow);
}

#[test]
fn two_armed_swallows_drop_two_frames() {
    let state = state();
    for _arming in 0..2 {
        state
            .swallow_next(WHAT.0, WHAT.1, WHAT.2)
            .expect("a header is a kind of the caller stream");
    }

    let verdicts: Vec<Verdict> = (0..3)
        .map(|_frame| state.observe(WHAT.0, WHAT.1, WHAT.2))
        .collect();

    assert_eq!(
        verdicts,
        [Verdict::Swallow, Verdict::Swallow, Verdict::Forward]
    );
}

#[test]
fn a_kind_the_stream_never_carries_cannot_be_armed_or_read() {
    let state = state();

    assert_eq!(
        state.swallow_next(Rpc::Invoke, Direction::ToNode, "Welcome"),
        Err(RelayError::UnknownKind {
            rpc: Rpc::Invoke,
            direction: Direction::ToNode,
            kind: "Welcome"
        })
    );
    assert_eq!(
        state.count_of(Rpc::Session, Direction::ToClient, "Header"),
        Err(RelayError::UnknownKind {
            rpc: Rpc::Session,
            direction: Direction::ToClient,
            kind: "Header"
        })
    );
}

#[test]
fn every_frame_variant_of_every_stream_is_named_by_a_kind_the_stream_lists() {
    let invoke_to_node = [
        invoke_client_frame::Frame::Header(CallHeader::default()),
        invoke_client_frame::Frame::Item(Item::default()),
        invoke_client_frame::Frame::Credits(Credits::default()),
        invoke_client_frame::Frame::HalfClose(HalfClose::default()),
        invoke_client_frame::Frame::Cancel(CancelCall::default()),
        invoke_client_frame::Frame::Detach(Detach {}),
    ]
    .map(|frame| InvokeClientFrame { frame: Some(frame) }.kind());
    let invoke_to_client = [
        invoke_server_frame::Frame::Accepted(Accepted::default()),
        invoke_server_frame::Frame::Item(Item::default()),
        invoke_server_frame::Frame::Credits(Credits::default()),
        invoke_server_frame::Frame::Progress(Progress::default()),
        invoke_server_frame::Frame::Branch(BranchResult::default()),
        invoke_server_frame::Frame::Final(Final::default()),
        invoke_server_frame::Frame::Moved(Moved::default()),
        invoke_server_frame::Frame::Keepalive(Keepalive {}),
    ]
    .map(|frame| InvokeServerFrame { frame: Some(frame) }.kind());
    let attach_to_node = [
        attach_client_frame::Frame::Header(AttachHeader::default()),
        attach_client_frame::Frame::Cancel(CancelCall::default()),
        attach_client_frame::Frame::Detach(Detach {}),
    ]
    .map(|frame| AttachClientFrame { frame: Some(frame) }.kind());

    assert_eq!(
        invoke_to_node,
        ["Header", "Item", "Credits", "HalfClose", "Cancel", "Detach"]
    );
    assert_eq!(
        invoke_to_client,
        [
            "Accepted",
            "Item",
            "Credits",
            "Progress",
            "Branch",
            "Final",
            "Moved",
            "Keepalive"
        ]
    );
    assert_eq!(attach_to_node, ["Header", "Cancel", "Detach"]);
    for kind in invoke_to_node {
        assert!(
            kinds(Rpc::Invoke, Direction::ToNode).contains(&kind),
            "{kind}"
        );
    }
    for kind in invoke_to_client {
        assert!(
            kinds(Rpc::Invoke, Direction::ToClient).contains(&kind),
            "{kind}"
        );
        assert!(
            kinds(Rpc::Attach, Direction::ToClient).contains(&kind),
            "{kind}"
        );
    }
    for kind in attach_to_node {
        assert!(
            kinds(Rpc::Attach, Direction::ToNode).contains(&kind),
            "{kind}"
        );
    }
}

#[test]
fn the_frames_of_a_session_are_named_in_both_directions() {
    let hello = SessionClientFrame {
        frame: Some(session_client_frame::Frame::Hello(Hello::default())),
    };
    let welcome = SessionServerFrame {
        frame: Some(session_server_frame::Frame::Welcome(Welcome::default())),
    };
    let result_ack = SessionServerFrame {
        frame: Some(session_server_frame::Frame::ResultAck(ResultAck::default())),
    };
    let cancel = SessionServerFrame {
        frame: Some(session_server_frame::Frame::Cancel(
            CancelInvocation::default(),
        )),
    };

    assert_eq!(hello.kind(), "Hello");
    assert_eq!(welcome.kind(), "Welcome");
    assert_eq!(result_ack.kind(), "ResultAck");
    assert_eq!(cancel.kind(), "Cancel");
    assert!(kinds(Rpc::Session, Direction::ToNode).contains(&"Hello"));
    assert!(kinds(Rpc::Session, Direction::ToClient).contains(&"ResultAck"));
}

#[test]
fn a_frame_that_holds_nothing_is_named_empty() {
    assert_eq!(InvokeClientFrame { frame: None }.kind(), "Empty");
    assert_eq!(SessionServerFrame { frame: None }.kind(), "Empty");
}

#[test]
fn the_unary_rpcs_carry_a_request_and_a_response() {
    for rpc in [Rpc::Cancel, Rpc::GetCall] {
        assert_eq!(kinds(rpc, Direction::ToNode), ["Request"]);
        assert_eq!(kinds(rpc, Direction::ToClient), ["Response"]);
    }
}

#[test]
fn the_relay_forwards_to_the_backends_in_turn() {
    let state = State::new(vec![
        "127.0.0.1:1".parse().expect("an address"),
        "127.0.0.1:2".parse().expect("an address"),
    ]);

    let first = state.next_backends();
    let second = state.next_backends();

    assert_eq!(
        first,
        [
            "127.0.0.1:1".parse().expect("an address"),
            "127.0.0.1:2".parse().expect("an address")
        ]
    );
    assert_eq!(
        second,
        [
            "127.0.0.1:2".parse().expect("an address"),
            "127.0.0.1:1".parse().expect("an address")
        ]
    );
}

#[test]
fn a_relay_with_no_backend_has_none_to_try() {
    assert_eq!(state().next_backends(), Vec::<SocketAddr>::new());
}

fn every(seconds: i64) -> prost_types::Duration {
    prost_types::Duration { seconds, nanos: 0 }
}

#[test]
fn an_accepted_frame_is_the_only_frame_that_announces_a_keepalive_interval() {
    let accepted = InvokeServerFrame {
        frame: Some(invoke_server_frame::Frame::Accepted(Accepted {
            keepalive_interval: Some(every(2)),
            ..Accepted::default()
        })),
    };
    let keepalive = InvokeServerFrame {
        frame: Some(invoke_server_frame::Frame::Keepalive(Keepalive {})),
    };

    assert_eq!(
        accepted.accepted().map(|frame| frame.keepalive_interval),
        Some(Some(every(2)))
    );
    assert_eq!(keepalive.accepted(), None);
    assert_eq!(InvokeClientFrame { frame: None }.accepted(), None);
}

#[test]
fn the_intervals_the_accepted_frames_announced_are_kept_in_the_order_they_crossed() {
    let state = state();

    state.announce_keepalive(Some(every(2)));
    state.announce_keepalive(None);
    state.announce_keepalive(Some(every(5)));

    assert_eq!(
        state.keepalive_intervals(),
        [Some(every(2)), None, Some(every(5))]
    );
}

#[test]
fn a_relay_that_carried_no_accepted_frame_announced_no_interval() {
    assert_eq!(
        state().keepalive_intervals(),
        Vec::<Option<prost_types::Duration>>::new()
    );
}

fn is_waiting(held: impl Future<Output = ()>) -> bool {
    let mut held = pin!(held);
    held.as_mut().poll(&mut Context::from_waker(Waker::noop())) == Poll::Pending
}

#[test]
fn a_direction_that_is_held_makes_its_frames_wait_and_no_other_direction_or_rpc() {
    let state = state();
    state.hold(Rpc::Session, Direction::ToClient);

    assert!(is_waiting(
        state.until_released(Rpc::Session, Direction::ToClient)
    ));
    assert!(!is_waiting(
        state.until_released(Rpc::Session, Direction::ToNode)
    ));
    assert!(!is_waiting(
        state.until_released(Rpc::Invoke, Direction::ToClient)
    ));
}

#[tokio::test]
async fn a_release_lets_the_frames_that_wait_cross() {
    let state = state();
    state.hold(Rpc::Session, Direction::ToClient);
    let mut waiting = pin!(state.until_released(Rpc::Session, Direction::ToClient));
    assert_eq!(
        waiting
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop())),
        Poll::Pending
    );

    state.release(Rpc::Session, Direction::ToClient);

    waiting.await;
    assert!(!is_waiting(
        state.until_released(Rpc::Session, Direction::ToClient)
    ));
}

#[test]
fn releasing_one_direction_leaves_another_that_is_held_waiting() {
    let state = state();
    state.hold(Rpc::Session, Direction::ToClient);
    state.hold(Rpc::Session, Direction::ToNode);

    state.release(Rpc::Session, Direction::ToNode);

    assert!(is_waiting(
        state.until_released(Rpc::Session, Direction::ToClient)
    ));
    assert!(!is_waiting(
        state.until_released(Rpc::Session, Direction::ToNode)
    ));
}

#[test]
fn a_frame_is_counted_when_it_is_read_and_not_when_it_crosses() {
    let state = state();
    state.hold(Rpc::Session, Direction::ToClient);

    assert_eq!(
        state.observe(Rpc::Session, Direction::ToClient, "Invocation"),
        Verdict::Forward
    );

    assert_eq!(
        state.seen(Rpc::Session, Direction::ToClient, "Invocation"),
        1
    );
    assert!(is_waiting(
        state.until_released(Rpc::Session, Direction::ToClient)
    ));
}
