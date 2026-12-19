use ostrel_gateway_proto::ostrel::gateway::v1::{
    AttemptRef, HeartbeatAck, Invocation, session_server_frame::Frame,
};

use super::*;

fn attempt(call_id: &str) -> AttemptRef {
    AttemptRef {
        call_id: call_id.to_owned(),
        ..AttemptRef::default()
    }
}

fn invocation_of(call_id: &str) -> Frame {
    Frame::Invocation(Invocation {
        r#ref: Some(attempt(call_id)),
        ..Invocation::default()
    })
}

#[test]
fn an_invocation_written_ahead_of_an_acknowledgement_is_the_one_given() {
    let written = vec![invocation_of("call-a")];

    assert_eq!(invocation_in(&written), Some(attempt("call-a")));
}

#[test]
fn the_invocation_is_found_among_frames_that_are_not_invocations() {
    let written = vec![
        Frame::HeartbeatAck(HeartbeatAck::default()),
        invocation_of("call-b"),
        Frame::HeartbeatAck(HeartbeatAck::default()),
    ];

    assert_eq!(invocation_in(&written), Some(attempt("call-b")));
}

#[test]
fn frames_with_no_invocation_give_none() {
    let written = vec![Frame::HeartbeatAck(HeartbeatAck::default())];

    assert_eq!(invocation_in(&written), None);
}

#[test]
fn the_first_of_two_invocations_is_the_one_given() {
    let written = vec![invocation_of("call-first"), invocation_of("call-second")];

    assert_eq!(invocation_in(&written), Some(attempt("call-first")));
}

#[test]
fn an_invocation_without_an_attempt_reference_gives_none() {
    let written = vec![Frame::Invocation(Invocation::default())];

    assert_eq!(invocation_in(&written), None);
}
