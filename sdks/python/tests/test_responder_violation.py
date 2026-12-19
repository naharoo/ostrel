from __future__ import annotations

from typing import TYPE_CHECKING

import pytest

from ostrel.responder import frames
from ostrel.responder.violation import SessionViolation, SessionViolationKind
from support import session_frames as s

if TYPE_CHECKING:
    from ostrel.gateway.v1 import gateway_pb2 as pb


@pytest.mark.parametrize(
    ("violation", "text"),
    [
        (
            SessionViolation(SessionViolationKind.EMPTY_FRAME),
            "a server frame of the session carries no frame",
        ),
        (
            SessionViolation(SessionViolationKind.FIRST_FRAME_NOT_WELCOME, frame="a Drained"),
            "the session's first frame is a Drained, not a Welcome",
        ),
        (
            SessionViolation(SessionViolationKind.WELCOME_TWICE),
            "the node welcomed the session twice",
        ),
        (
            SessionViolation(SessionViolationKind.WELCOME_WITHOUT_SESSION_ID),
            "the Welcome names no session id",
        ),
        (
            SessionViolation(SessionViolationKind.WELCOME_HEARTBEAT_INTERVAL),
            "the Welcome names no positive heartbeat interval",
        ),
        (
            SessionViolation(SessionViolationKind.WELCOME_LEASE_TTL),
            "the Welcome names no positive lease ttl",
        ),
        (
            SessionViolation(SessionViolationKind.NO_ATTEMPT),
            "a frame of the session names no attempt",
        ),
        (
            SessionViolation(SessionViolationKind.ATTEMPT_UNREADABLE, attempt="x//1"),
            "the session names `x//1`, which is no attempt",
        ),
        (
            SessionViolation(SessionViolationKind.REG_ID_UNREADABLE, reg_id="x"),
            "the session names `x`, which is no registration",
        ),
        (
            SessionViolation(SessionViolationKind.ATTEMPT_STATE_UNREADABLE),
            "a HeartbeatAck reports an attempt in a state this sdk cannot read",
        ),
        (
            SessionViolation(SessionViolationKind.UNEXPECTED_FRAME, frame="a Drained"),
            "the session carried a Drained, which a responder of unary ops never receives",
        ),
        (
            SessionViolation(SessionViolationKind.CREDITS_UNREQUESTED),
            "the node sent an invocation the responder granted no credit for",
        ),
    ],
)
def test_every_violation_says_what_the_node_did(violation: SessionViolation, text: str) -> None:
    assert str(violation) == text


def test_a_violation_compares_by_what_it_says() -> None:
    first = SessionViolation(SessionViolationKind.WELCOME_TWICE)
    assert first == SessionViolation(SessionViolationKind.WELCOME_TWICE)
    assert first != SessionViolation(SessionViolationKind.NO_ATTEMPT)
    assert first != "the node welcomed the session twice"
    assert hash(first) == hash(SessionViolation(SessionViolationKind.WELCOME_TWICE))


def test_a_drained_nobody_asked_for_is_a_violation_that_names_it() -> None:
    assert str(SessionViolation.drained_unasked()) == (
        "the session carried a Drained, which a responder of unary ops never receives"
    )


@pytest.mark.parametrize(
    ("frame", "name"),
    [
        (s.welcome(), "a Welcome"),
        (s.registered(), "a Registered"),
        (s.register_failed(), "a RegisterFailed"),
        (s.invocation(), "an Invocation"),
        (s.heartbeat_ack(), "a HeartbeatAck"),
        (s.result_ack(), "a ResultAck"),
        (s.cancel(), "a CancelInvocation"),
        (s.item(), "an item"),
        (s.stream_credits(), "stream credits"),
        (s.half_close(), "a half-close"),
        (s.stream_end(), "a stream end"),
        (s.reauth_ok(), "a ReAuthOk"),
        (s.go_away(), "a GoAway"),
        (s.drained(), "a Drained"),
    ],
)
def test_every_server_frame_has_the_name_a_violation_calls_it_by(
    frame: pb.SessionServerFrame, name: str
) -> None:
    assert frames.name_of(frame) == name
