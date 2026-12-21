from __future__ import annotations

from typing import TYPE_CHECKING

import pytest

from ostrel import metadata
from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.outcome import OutcomeCode, RejectReason
from ostrel.responder import frames
from ostrel.responder.details import CallDetails, ForwardedToken, Identity
from ostrel.responder.frames import (
    AttemptCancelRequested,
    AttemptGone,
    AttemptRunning,
    Cancel,
    Drained,
    GoAway,
    HeartbeatAck,
    InvocationFault,
    Invoked,
    ReAuthed,
    Registered,
    RegisterFailed,
    ResultAck,
    StreamCredits,
    StreamEnd,
    StreamHalfClose,
    StreamItem,
    UnreadableInvocation,
    Welcome,
    served_of,
)
from ostrel.responder.handled import Response
from ostrel.responder.ids import AttemptRef
from ostrel.responder.pattern import StreamKind, StreamStart
from ostrel.responder.reported import Failed
from ostrel.responder.violation import SessionViolation, SessionViolationKind
from support import session_frames as s

if TYPE_CHECKING:
    from collections.abc import Mapping

CALL, OTHER_CALL, REG = s.CALL, s.OTHER_CALL, s.REG
ATTEMPT = AttemptRef(CALL, "", 1)


def wire_attempt(number: int = 1) -> pb.AttemptRef:
    return pb.AttemptRef(call_id=CALL, branch="", attempt=number)


def violation_of(frame: pb.SessionServerFrame) -> SessionViolation:
    with pytest.raises(SessionViolation) as raised:
        served_of(frame)
    return raised.value


def served_welcome(**fields: object) -> Welcome:
    served = served_of(s.welcome(**fields))  # type: ignore[arg-type]
    assert isinstance(served, Welcome)
    return served


def invoked(frame: pb.SessionServerFrame) -> Invoked:
    served = served_of(frame)
    assert isinstance(served, Invoked), served
    return served


def unreadable(frame: pb.SessionServerFrame) -> UnreadableInvocation:
    served = served_of(frame)
    assert isinstance(served, UnreadableInvocation), served
    return served


# --- what a responder writes ---


def test_a_hello_names_the_sdk_the_protocol_and_the_capabilities_and_resumes_nothing() -> None:
    hello = frames.hello(None)
    assert hello.WhichOneof("frame") == "hello"
    assert hello.hello == metadata.hello()
    assert list(hello.hello.capabilities) == ["drain_ack", "progress", "resume", "streams"]
    assert not hello.hello.HasField("resume")


def test_a_hello_of_a_resumed_session_carries_what_is_resumed() -> None:
    register = pb.Register(reg_ref="registration", reg_id=REG, group="g", capacity=4)
    hello = frames.hello(frames.resume("s_0", [register], [ATTEMPT]))
    assert hello.hello.resume == pb.Resume(
        previous_session_id="s_0", registrations=[register], in_flight=[wire_attempt()]
    )


def test_a_register_a_grant_a_drain_a_deregister_and_a_reauth_are_the_frames_of_their_names() -> (
    None
):
    register = pb.Register(reg_ref="registration", group="g")
    assert frames.register(register) == pb.SessionClientFrame(register=register)
    assert frames.grant(REG, 3) == pb.SessionClientFrame(grant=pb.GrantInvocations(reg_id=REG, n=3))
    assert frames.drain() == pb.SessionClientFrame(drain=pb.Drain())
    assert frames.deregister(REG) == pb.SessionClientFrame(deregister=pb.Deregister(reg_id=REG))
    assert frames.reauth("tok-2") == pb.SessionClientFrame(reauth=pb.ReAuth(access_token="tok-2"))  # noqa: S106


def test_a_heartbeat_lists_the_attempts_in_flight_without_progress() -> None:
    other = AttemptRef(OTHER_CALL, "emea", 2)
    beat = frames.heartbeat([ATTEMPT, other])
    assert [(entry.ref, entry.HasField("progress")) for entry in beat.heartbeat.in_flight] == [
        (wire_attempt(), False),
        (pb.AttemptRef(call_id=OTHER_CALL, branch="emea", attempt=2), False),
    ]
    assert frames.heartbeat([]) == pb.SessionClientFrame(heartbeat=pb.Heartbeat())


def test_a_progress_heartbeat_carries_only_the_attempt_that_made_progress() -> None:
    beat = frames.progress_heartbeat(ATTEMPT, 40, "halfway")
    assert len(beat.heartbeat.in_flight) == 1
    entry = beat.heartbeat.in_flight[0]
    assert entry.ref == wire_attempt()
    assert (entry.progress.percent, entry.progress.message) == (40, "halfway")
    without_percent = frames.progress_heartbeat(ATTEMPT, None, "no number")
    assert not without_percent.heartbeat.in_flight[0].progress.HasField("percent")


def test_a_result_frame_carries_the_result_of_its_attempt() -> None:
    frame = frames.result(ATTEMPT, Response(b"done"))
    assert frame == pb.SessionClientFrame(result=pb.Result(ref=wire_attempt(), payload=b"done"))
    failed = frames.result(ATTEMPT, Failed.PANICKED)
    assert failed.result.failure.detail == "the handler panicked"


def test_an_item_and_the_credits_of_a_stream_are_written_with_their_attempt() -> None:
    assert frames.stream_item(ATTEMPT, 4, b"abc") == pb.SessionClientFrame(
        item=pb.SessionItem(ref=wire_attempt(), seq=4, payload=b"abc")
    )
    assert frames.stream_credits(ATTEMPT, 2, 300) == pb.SessionClientFrame(
        stream_credits=pb.SessionCredits(ref=wire_attempt(), items=2, bytes=300)
    )


# --- what a node writes: the session ---


def test_a_welcome_tells_the_session_its_cadence_its_capabilities_and_the_attempts_that_ended() -> (
    None
):
    welcome = served_welcome(
        session_id="s_9",
        heartbeat=2.5,
        lease=7.0,
        capabilities=["progress", "resume"],
        gone=[s.attempt(OTHER_CALL, 3)],
    )
    assert welcome.session_id == "s_9"
    assert (welcome.heartbeat_interval, welcome.lease_ttl) == (2.5, 7.0)
    assert welcome.lists("progress")
    assert not welcome.lists("streams")
    assert welcome.gone == (AttemptRef(OTHER_CALL, "", 3),)
    assert not welcome.deprecated
    assert served_welcome(deprecated=True).deprecated


@pytest.mark.parametrize(
    ("fields", "kind"),
    [
        ({"session_id": ""}, SessionViolationKind.WELCOME_WITHOUT_SESSION_ID),
        ({"heartbeat": None}, SessionViolationKind.WELCOME_HEARTBEAT_INTERVAL),
        ({"heartbeat": 0.0}, SessionViolationKind.WELCOME_HEARTBEAT_INTERVAL),
        ({"heartbeat": -1.0}, SessionViolationKind.WELCOME_HEARTBEAT_INTERVAL),
        ({"lease": None}, SessionViolationKind.WELCOME_LEASE_TTL),
        ({"lease": 0.0}, SessionViolationKind.WELCOME_LEASE_TTL),
        ({"lease": -0.5}, SessionViolationKind.WELCOME_LEASE_TTL),
    ],
)
def test_a_welcome_that_names_no_session_or_no_positive_cadence_is_a_violation(
    fields: dict[str, object], kind: SessionViolationKind
) -> None:
    assert violation_of(s.welcome(**fields)).kind is kind  # type: ignore[arg-type]


def test_a_welcome_that_names_an_attempt_that_is_no_attempt_is_a_violation() -> None:
    violation = violation_of(s.welcome(gone=[s.attempt("nope", 1)]))
    assert violation.kind is SessionViolationKind.ATTEMPT_UNREADABLE
    assert str(violation) == "the session names `nope//1`, which is no attempt"


def test_the_first_frame_must_be_a_welcome_and_names_what_it_was() -> None:
    assert frames.first_welcome(s.welcome()).session_id == s.SESSION
    with pytest.raises(SessionViolation) as raised:
        frames.first_welcome(s.registered())
    assert raised.value.kind is SessionViolationKind.FIRST_FRAME_NOT_WELCOME
    assert str(raised.value) == "the session's first frame is a Registered, not a Welcome"
    with pytest.raises(SessionViolation) as empty:
        frames.first_welcome(pb.SessionServerFrame())
    assert empty.value.kind is SessionViolationKind.EMPTY_FRAME


def test_a_frame_that_carries_no_frame_is_a_violation() -> None:
    violation = violation_of(pb.SessionServerFrame())
    assert violation.kind is SessionViolationKind.EMPTY_FRAME
    assert str(violation) == "a server frame of the session carries no frame"


def test_a_registered_answers_the_reference_of_the_registration_with_its_id() -> None:
    assert served_of(s.registered("registration-1", REG)) == Registered("registration-1", REG)


def test_a_registered_with_an_id_that_is_no_registration_is_a_violation() -> None:
    violation = violation_of(s.registered(reg_id="nope"))
    assert violation.kind is SessionViolationKind.REG_ID_UNREADABLE
    assert str(violation) == "the session names `nope`, which is no registration"


def test_a_register_failed_tells_the_reason_and_the_violations() -> None:
    frame = s.register_failed("registration", pb.INCOMPATIBLE_CONTRACT, ["a", "b"])
    assert served_of(frame) == RegisterFailed(
        "registration", RejectReason.INCOMPATIBLE_CONTRACT, ["a", "b"]
    )


def test_a_heartbeat_ack_tells_the_state_of_every_attempt_and_whether_each_registration_lives() -> (
    None
):
    ack = served_of(
        s.heartbeat_ack(
            registrations=[(REG, True), (s.OTHER_REG, False)],
            attempts=[
                (s.attempt(CALL), pb.AttemptState.RUNNING, ""),
                (s.attempt(OTHER_CALL), pb.AttemptState.CANCEL_REQUESTED, "why"),
                (s.attempt(s.THIRD_CALL), pb.AttemptState.GONE, ""),
            ],
        )
    )
    assert ack == HeartbeatAck(
        registrations=[(REG, True), (s.OTHER_REG, False)],
        attempts=[
            (AttemptRef(CALL, "", 1), AttemptRunning()),
            (AttemptRef(OTHER_CALL, "", 1), AttemptCancelRequested("why")),
            (AttemptRef(s.THIRD_CALL, "", 1), AttemptGone()),
        ],
    )


def test_a_heartbeat_ack_with_an_attempt_in_no_state_is_a_violation() -> None:
    frame = s.heartbeat_ack(attempts=[(s.attempt(), pb.AttemptState.STATE_UNSPECIFIED, "")])
    assert violation_of(frame).kind is SessionViolationKind.ATTEMPT_STATE_UNREADABLE


def test_a_heartbeat_ack_naming_no_attempt_or_one_that_is_none_is_a_violation() -> None:
    nameless = pb.SessionServerFrame(heartbeat_ack=pb.HeartbeatAck())
    nameless.heartbeat_ack.attempts.add(state=pb.AttemptState.RUNNING)
    assert violation_of(nameless).kind is SessionViolationKind.NO_ATTEMPT
    unreadable_attempt = s.heartbeat_ack(
        attempts=[(s.attempt("nope"), pb.AttemptState.RUNNING, "")]
    )
    assert violation_of(unreadable_attempt).kind is SessionViolationKind.ATTEMPT_UNREADABLE
    unreadable_registration = s.heartbeat_ack(registrations=[("nope", True)])
    assert violation_of(unreadable_registration).kind is SessionViolationKind.REG_ID_UNREADABLE


def test_a_result_ack_tells_whether_the_node_took_the_result_and_whether_to_send_it_again() -> None:
    assert served_of(s.result_ack(s.attempt(), accepted=False, retry=True)) == ResultAck(
        ATTEMPT, accepted=False, retry=True
    )
    assert served_of(s.result_ack()) == ResultAck(ATTEMPT, accepted=True, retry=False)


def test_a_cancel_names_the_attempt_and_the_reason() -> None:
    assert served_of(s.cancel(s.attempt(CALL, 2), "no longer needed")) == Cancel(
        AttemptRef(CALL, "", 2), "no longer needed"
    )


@pytest.mark.parametrize(("wait", "expected"), [(None, None), (1.5, 1.5), (0.0, 0.0), (-2.0, None)])
def test_a_go_away_names_the_wait_before_reconnecting_when_it_names_a_usable_one(
    wait: float | None, expected: float | None
) -> None:
    assert served_of(s.go_away(wait)) == GoAway(expected)


def test_a_reauth_ok_and_a_drained_are_read_and_say_nothing_more() -> None:
    assert served_of(s.reauth_ok()) == ReAuthed()
    assert served_of(s.drained()) == Drained()


# --- what a node writes: streams ---


def test_an_item_of_a_stream_is_read_with_its_attempt_its_number_and_its_bytes() -> None:
    assert served_of(s.item(s.attempt(CALL, 2), 5, b"abc")) == StreamItem(
        AttemptRef(CALL, "", 2), 5, b"abc"
    )


def test_the_credits_of_a_stream_are_read_with_their_items_and_bytes() -> None:
    assert served_of(s.stream_credits(s.attempt(), 3, 900)) == StreamCredits(ATTEMPT, 3, 900)


def test_a_half_close_is_read_with_the_number_of_its_marker() -> None:
    assert served_of(s.half_close(s.attempt(), 7)) == StreamHalfClose(ATTEMPT, 7)


def test_the_end_of_a_stream_is_read_with_the_code_and_detail_code_of_its_outcome() -> None:
    frame = s.stream_end(s.attempt(), pb.DEADLINE_EXCEEDED, "IDLE")
    assert served_of(frame) == StreamEnd(ATTEMPT, OutcomeCode.DEADLINE_EXCEEDED, "IDLE")


def test_the_end_of_a_stream_that_names_no_outcome_or_no_known_code_is_an_interruption() -> None:
    expected = StreamEnd(ATTEMPT, OutcomeCode.STREAM_INTERRUPTED, "")
    assert served_of(s.stream_end(s.attempt(), None)) == expected
    unspecified = s.stream_end(s.attempt(), pb.OUTCOME_CODE_UNSPECIFIED, "ignored")
    assert served_of(unspecified) == StreamEnd(ATTEMPT, OutcomeCode.STREAM_INTERRUPTED, "ignored")


@pytest.mark.parametrize(
    "frame",
    [
        pb.SessionServerFrame(item=pb.SessionItem(seq=1)),
        pb.SessionServerFrame(stream_credits=pb.SessionCredits(items=1)),
        pb.SessionServerFrame(half_close=pb.SessionHalfClose(seq=1)),
        pb.SessionServerFrame(stream_end=pb.StreamEnd()),
        pb.SessionServerFrame(cancel=pb.CancelInvocation()),
        pb.SessionServerFrame(result_ack=pb.ResultAck()),
    ],
)
def test_a_frame_that_names_no_attempt_is_a_violation(frame: pb.SessionServerFrame) -> None:
    assert violation_of(frame).kind is SessionViolationKind.NO_ATTEMPT


def test_a_frame_that_names_a_zero_attempt_or_a_bad_branch_or_call_is_a_violation() -> None:
    for ref in (s.attempt(CALL, 0), s.attempt(CALL, 1, "NOT A GROUP"), s.attempt("nope", 1)):
        violation = violation_of(s.cancel(ref))
        assert violation.kind is SessionViolationKind.ATTEMPT_UNREADABLE
        assert str(violation) == (
            f"the session names `{ref.call_id}/{ref.branch}/{ref.attempt}`, which is no attempt"
        )


# --- what a node writes: invocations ---


def test_a_map_of_the_node_is_listed_in_name_order() -> None:
    unsorted = {"zone": "a", "alpha": "b", "mid": "c"}
    assert list(frames.by_name(unsorted).items()) == [("alpha", "b"), ("mid", "c"), ("zone", "a")]


def test_the_metadata_and_labels_of_an_invocation_are_read_through_the_name_order(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    frame = s.invocation()
    frame.invocation.metadata["k"] = "v"
    frame.invocation.client.labels["c"] = "1"
    frame.invocation.user.id = "u"
    frame.invocation.user.labels["u"] = "2"
    seen: list[dict[str, str]] = []

    def spy(pairs: Mapping[str, str]) -> dict[str, str]:
        seen.append(dict(pairs))
        return {"through": "by_name"}

    monkeypatch.setattr(frames, "by_name", spy)
    details = invoked(frame).details
    assert seen == [{"k": "v"}, {"c": "1"}, {"u": "2"}]
    assert details.metadata == {"through": "by_name"}
    assert details.client.labels == {"through": "by_name"}
    assert details.user is not None
    assert details.user.labels == {"through": "by_name"}


def test_an_invocation_tells_the_handler_everything_the_node_knows_of_the_call() -> None:
    frame = s.invocation(payload=b"hello")
    body = frame.invocation
    body.idempotency_key = "key-1"
    body.metadata["trace"] = "yes"
    body.metadata["alpha"] = "first"
    body.declared_errors.extend(["acme.B", "acme.A"])
    body.request_type, body.response_type = "acme.Req", "acme.Resp"
    body.tenant = "t1"
    body.forwarded_token = "user-token"  # noqa: S105
    s.set_time(body.attempt_deadline, s.DEADLINE + 5)
    s.set_duration(body.time_left, 12.5)
    body.client.labels["zone"] = "a"
    body.client.labels["team"] = "billing"
    body.client.attributes["vip"].bool_value = True
    body.user.id = "u1"
    body.trace.traceparent = "00-" + "a" * 32 + "-" + "b" * 16 + "-01"

    served = invoked(frame)

    assert (served.reg_id, served.op, served.payload) == (
        REG,
        "acme.orders.v1.Orders/Create",
        b"hello",
    )
    assert served.time_left == 12.5
    assert served.stream is None
    assert served.trace == body.trace
    details = served.details
    assert details.attempt == ATTEMPT
    assert details.deadline == s.DEADLINE
    assert details.attempt_deadline == s.DEADLINE + 5
    assert details.declared_errors == ("acme.B", "acme.A")
    assert (details.request_type, details.response_type) == ("acme.Req", "acme.Resp")
    assert details.idempotency_key == "key-1"
    assert list(details.metadata.items()) == [("alpha", "first"), ("trace", "yes")]
    assert details.tenant == "t1"
    assert details.forwarded_token == ForwardedToken("user-token")
    assert details.client.id == "billing"
    assert list(details.client.labels.items()) == [("team", "billing"), ("zone", "a")]
    vip = details.client.attributes.get("vip") if details.client.attributes else None
    assert vip is not None
    assert vip.as_bool() is True
    assert details.user == Identity("u1", {}, None)


def test_an_invocation_with_no_key_no_user_no_token_and_no_time_left_says_so() -> None:
    served = invoked(s.invocation(payload=None))
    details = served.details
    assert served.payload == b""
    assert served.time_left is None
    assert served.trace is None
    assert (details.idempotency_key, details.user, details.forwarded_token) == (None, None, None)
    assert details.attempt_deadline is None
    assert details.client.attributes is None


def test_an_invocation_of_a_user_with_no_id_has_no_user() -> None:
    frame = s.invocation()
    frame.invocation.user.labels["x"] = "y"
    assert invoked(frame).details.user is None


def test_the_deadline_of_an_attempt_is_the_earlier_of_the_calls_and_the_attempts() -> None:
    sooner, later = s.invocation(), s.invocation()
    s.set_time(sooner.invocation.attempt_deadline, s.DEADLINE - 10)
    s.set_time(later.invocation.attempt_deadline, s.DEADLINE + 10)
    assert invoked(sooner).details.deadline == s.DEADLINE - 10
    assert invoked(sooner).details.attempt_deadline == s.DEADLINE - 10
    assert invoked(later).details.deadline == s.DEADLINE
    assert invoked(later).details.attempt_deadline == s.DEADLINE + 10


def test_an_invocation_that_says_its_attempt_has_no_time_left_carries_zero_and_not_none() -> None:
    frame = s.invocation()
    frame.invocation.time_left.SetInParent()
    assert invoked(frame).time_left == 0.0


@pytest.mark.parametrize(
    ("change", "fault"),
    [
        (lambda b: b.ClearField("ref"), InvocationFault.NO_ATTEMPT),
        (lambda b: setattr(b.ref, "call_id", "nope"), InvocationFault.ATTEMPT_UNREADABLE),
        (lambda b: setattr(b.ref, "attempt", 0), InvocationFault.ATTEMPT_UNREADABLE),
        (lambda b: setattr(b.ref, "branch", "NOT A GROUP"), InvocationFault.ATTEMPT_UNREADABLE),
    ],
)
def test_an_invocation_that_names_no_readable_attempt_cannot_be_answered(
    change: object, fault: InvocationFault
) -> None:
    frame = s.invocation()
    change(frame.invocation)  # type: ignore[operator]
    served = unreadable(frame)
    assert served.attempt is None
    assert served.fault is fault
    assert served.reg_id == REG


@pytest.mark.parametrize(
    ("change", "fault"),
    [
        (lambda b: setattr(b, "op", "nope"), InvocationFault.OP_UNREADABLE),
        (lambda b: setattr(b, "reg_id", "nope"), InvocationFault.REGISTRATION_UNREADABLE),
        (lambda b: b.ClearField("deadline"), InvocationFault.NO_DEADLINE),
        (lambda b: setattr(b.deadline, "seconds", 10**12), InvocationFault.DEADLINE_NOT_A_TIME),
        (
            lambda b: setattr(b.attempt_deadline, "seconds", 10**12),
            InvocationFault.DEADLINE_NOT_A_TIME,
        ),
        (lambda b: setattr(b.time_left, "seconds", -1), InvocationFault.TIME_LEFT_NEGATIVE),
        (lambda b: b.ClearField("client"), InvocationFault.NO_CLIENT),
        *[
            (
                lambda b, number=number: setattr(b, "exchange_pattern", number),
                InvocationFault.EXCHANGE_PATTERN_UNREADABLE,
            )
            for number in (0, 99, -1)
        ],
    ],
)
def test_an_invocation_that_cannot_be_run_but_names_its_attempt_can_be_answered(
    change: object, fault: InvocationFault
) -> None:
    frame = s.invocation()
    change(frame.invocation)  # type: ignore[operator]
    served = unreadable(frame)
    assert served.attempt == ATTEMPT
    assert served.fault is fault
    assert served.reg_id == (None if fault is InvocationFault.REGISTRATION_UNREADABLE else REG)


def test_an_invocation_names_the_registration_it_was_claimed_for_or_none() -> None:
    assert invoked(s.invocation(reg_id=REG)).reg_id == REG
    served = unreadable(s.invocation(reg_id=None))
    assert served.reg_id is None
    assert served.fault is InvocationFault.REGISTRATION_UNREADABLE


def test_the_faults_of_an_invocation_say_what_was_wrong_with_it() -> None:
    assert str(InvocationFault.NO_DEADLINE) == "the invocation carries no deadline"
    assert (
        str(InvocationFault.NO_REQUEST) == "the invocation of a request-stream carries no request"
    )


# --- streaming invocations ---


def streaming(pattern: int, *, payload: bytes | None = b"first") -> pb.SessionServerFrame:
    frame = s.invocation(pattern=pattern, payload=payload)
    frame.invocation.initial_credits = 8
    frame.invocation.initial_credit_bytes = 1000
    return frame


@pytest.mark.parametrize(
    ("pattern", "kind", "carries"),
    [
        (pb.REQUEST_STREAM, StreamKind.REQUEST_STREAM, False),
        (pb.STREAM_REQUEST, StreamKind.STREAM_REQUEST, True),
        (pb.CHANNEL, StreamKind.CHANNEL, True),
    ],
)
def test_an_invocation_of_each_streaming_pattern_tells_its_kind_its_grant_and_item_one(
    pattern: int,
    kind: StreamKind,
    carries: bool,  # noqa: FBT001
) -> None:
    served = invoked(streaming(pattern))
    assert served.stream == StreamStart(
        kind=kind,
        first_item_carried=carries,
        credits=8,
        credit_bytes=1000,
        max_item_bytes=2**64 - 1,
        max_items=None,
    )


def test_an_invocation_of_a_stream_with_no_payload_carries_no_first_item() -> None:
    served = invoked(streaming(pb.CHANNEL, payload=None))
    assert served.stream is not None
    assert served.stream.first_item_carried is False


def test_an_invocation_tells_the_limits_of_its_stream_and_a_zero_max_items_is_no_limit() -> None:
    frame = streaming(pb.CHANNEL)
    frame.invocation.stream.max_item_bytes = 64
    frame.invocation.stream.max_items = 5
    served = invoked(frame)
    assert served.stream is not None
    assert (served.stream.max_item_bytes, served.stream.max_items) == (64, 5)
    frame.invocation.stream.max_items = 0
    assert invoked(frame).stream.max_items is None  # type: ignore[union-attr]


def test_an_invocation_of_a_request_stream_with_no_request_cannot_be_run() -> None:
    served = unreadable(streaming(pb.REQUEST_STREAM, payload=None))
    assert served.fault is InvocationFault.NO_REQUEST
    assert served.attempt == ATTEMPT


def test_an_invocation_of_a_unary_op_tells_no_stream() -> None:
    assert invoked(s.invocation(pattern=pb.REQUEST_RESPONSE)).stream is None


def test_call_details_are_the_value_the_handler_context_is_made_from() -> None:
    details = invoked(s.invocation()).details
    assert isinstance(details, CallDetails)
