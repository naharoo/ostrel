"""How a call ends: the codes of the wire, the failures the SDK decides, and the final frame."""

from __future__ import annotations

from pathlib import Path

import pytest

from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.outcome import (
    CallFailed,
    CallState,
    Executed,
    Interruption,
    OutcomeCode,
    ProtocolViolation,
    RejectReason,
    ReportedError,
    Response,
    RpcCode,
    ServerFrameKind,
    StreamBreak,
    Violation,
    _Break,
    completion_of_final,
)
from ostrel.token import AssertionEmptyError
from support.outcomes import break_of, why


def final(
    code: int,
    *,
    executed: int = 0,
    app_error: pb.AppError | None = None,
    payload: bytes = b"",
) -> pb.Final:
    frame = pb.Final(payload=payload)
    frame.outcome.code = code  # type: ignore[assignment]
    frame.outcome.executed = executed  # type: ignore[assignment]
    if app_error is not None:
        frame.outcome.app_error.CopyFrom(app_error)
    return frame


@pytest.mark.parametrize(
    ("wire", "code", "transient", "debug"),
    [
        (0, RpcCode.OK, False, "Ok"),
        (1, RpcCode.CANCELLED, True, "Cancelled"),
        (2, RpcCode.UNKNOWN, True, "Unknown"),
        (3, RpcCode.INVALID_ARGUMENT, False, "InvalidArgument"),
        (4, RpcCode.DEADLINE_EXCEEDED, True, "DeadlineExceeded"),
        (5, RpcCode.NOT_FOUND, False, "NotFound"),
        (6, RpcCode.ALREADY_EXISTS, False, "AlreadyExists"),
        (7, RpcCode.PERMISSION_DENIED, False, "PermissionDenied"),
        (8, RpcCode.RESOURCE_EXHAUSTED, True, "ResourceExhausted"),
        (9, RpcCode.FAILED_PRECONDITION, False, "FailedPrecondition"),
        (10, RpcCode.ABORTED, True, "Aborted"),
        (11, RpcCode.OUT_OF_RANGE, False, "OutOfRange"),
        (12, RpcCode.UNIMPLEMENTED, False, "Unimplemented"),
        (13, RpcCode.INTERNAL, True, "Internal"),
        (14, RpcCode.UNAVAILABLE, True, "Unavailable"),
        (15, RpcCode.DATA_LOSS, False, "DataLoss"),
        (16, RpcCode.UNAUTHENTICATED, False, "Unauthenticated"),
    ],
)
def test_an_rpc_status_is_read_with_the_transience_the_rust_sdk_gives_it(
    wire: int,
    code: RpcCode,
    transient: object,
    debug: str,
) -> None:
    assert RpcCode.from_wire(wire) is code
    assert code.value == wire
    assert code.is_transient is bool(transient)
    assert code.debug_name == debug


@pytest.mark.parametrize("wire", [-1, 17, 99])
def test_an_rpc_status_no_one_defined_is_unknown(wire: int) -> None:
    assert RpcCode.from_wire(wire) is RpcCode.UNKNOWN


def test_the_codes_of_the_wire_are_read_by_value_and_what_is_unspecified_is_not_a_code() -> None:
    assert OutcomeCode.of(pb.OK) is OutcomeCode.OK
    assert OutcomeCode.of(pb.INTERNAL) is OutcomeCode.INTERNAL
    assert OutcomeCode.of(0) is None
    assert OutcomeCode.of(99) is None
    assert Executed.of(pb.NO) is Executed.NO
    assert Executed.of(pb.YES) is Executed.YES
    assert Executed.of(pb.UNKNOWN) is Executed.UNKNOWN
    assert Executed.of(0) is Executed.UNSPECIFIED
    assert Executed.of(42) is Executed.UNSPECIFIED
    assert RejectReason.of(pb.INVALID_ARGUMENT) is RejectReason.INVALID_ARGUMENT
    assert RejectReason.of(0) is RejectReason.UNSPECIFIED
    assert RejectReason.of(42) is RejectReason.UNSPECIFIED
    assert CallState.of(pb.RUNNING) is CallState.RUNNING
    assert CallState.of(0) is None
    assert CallState.of(42) is None


def test_an_ok_final_is_the_response() -> None:
    assert completion_of_final(final(pb.OK, payload=b"answer")) == Response(b"answer")


def test_a_declared_error_final_carries_what_the_responder_reported() -> None:
    frame = final(
        pb.APP_ERROR,
        executed=pb.YES,
        app_error=pb.AppError(type="acme.Out", payload=b"x", retryable=True, message="no stock"),
    )
    assert completion_of_final(frame) == ReportedError(
        "acme.Out", b"x", retryable=True, message="no stock", executed=Executed.YES
    )


@pytest.mark.parametrize(
    ("frame", "violation"),
    [
        (pb.Final(), Violation.FINAL_WITHOUT_OUTCOME),
        (final(pb.APP_ERROR), Violation.APP_ERROR_WITHOUT_ERROR),
        (final(0), Violation.OUTCOME_UNREADABLE),
        (final(99), Violation.OUTCOME_UNREADABLE),
    ],
)
def test_a_final_that_says_nothing_readable_is_a_broken_protocol(
    frame: pb.Final, violation: Violation
) -> None:
    completion = completion_of_final(frame)
    assert isinstance(completion, CallFailed)
    assert completion.interruption == Interruption.protocol(ProtocolViolation(violation))
    assert (completion.code, completion.executed) == (OutcomeCode.INTERNAL, Executed.UNKNOWN)


@pytest.mark.parametrize(
    "code",
    [
        pb.REJECTED,
        pb.THROTTLED,
        pb.OVERLOADED,
        pb.NO_RESPONDERS,
        pb.UNAVAILABLE,
        pb.RESPONDER_LOST,
        pb.RESPONDER_FAILED,
        pb.DEADLINE_EXCEEDED,
        pb.CANCELLED,
        pb.STREAM_INTERRUPTED,
        pb.INCOMPLETE,
        pb.IDEMPOTENCY_CONFLICT,
        pb.RESULT_EXPIRED,
        pb.INTERNAL,
    ],
)
def test_every_other_outcome_is_a_failure_with_what_the_gateway_said_of_it(code: int) -> None:
    frame = final(code, executed=pb.NO)
    frame.outcome.reject_reason = pb.PERMISSION_DENIED
    frame.outcome.detail = "why"
    frame.outcome.detail_code = "WHY_CODE"
    frame.outcome.attempts = 3
    frame.outcome.retry_after.seconds = 2
    frame.outcome.retry_after.nanos = 500_000_000
    failure = completion_of_final(frame)
    assert isinstance(failure, CallFailed)
    assert failure.code is OutcomeCode.of(code)
    assert (failure.executed, failure.reject_reason) == (
        Executed.NO,
        RejectReason.PERMISSION_DENIED,
    )
    assert (failure.detail, failure.detail_code, failure.attempts) == ("why", "WHY_CODE", 3)
    assert failure.retry_after == 2.5
    assert failure.interruption is None
    assert str(failure) == f"the call ended {failure.code.name}, executed NO: why"


def test_a_failure_without_detail_or_an_interruption_names_only_its_code_and_whether_it_ran() -> (
    None
):
    failure = completion_of_final(final(pb.UNAVAILABLE, executed=pb.UNKNOWN))
    assert isinstance(failure, CallFailed)
    assert str(failure) == "the call ended UNAVAILABLE, executed UNKNOWN"
    assert failure.retry_after is None


@pytest.mark.parametrize("seconds", [-1, 0])
def test_a_retry_after_that_is_no_time_to_wait_is_absent_unless_it_is_zero(seconds: int) -> None:
    frame = final(pb.OVERLOADED)
    frame.outcome.retry_after.seconds = seconds
    failure = completion_of_final(frame)
    assert isinstance(failure, CallFailed)
    assert failure.retry_after == (0.0 if seconds == 0 else None)


CAUSE = StreamBreak.closed()
VIOLATION = ProtocolViolation(Violation.ACCEPTED_TWICE)


def test_a_call_every_sending_of_which_was_never_written_was_not_executed() -> None:
    failed = CallFailed.interrupted(
        Interruption.before_accepted(StreamBreak.never_written("nobody home"))
    )
    assert (failed.code, failed.executed) == (OutcomeCode.UNAVAILABLE, Executed.NO)
    assert failed.reject_reason is RejectReason.UNSPECIFIED
    assert break_of(failed) == StreamBreak.never_written("nobody home")
    assert "no sending of the call reached a node: nobody home" in why(failed)


def test_a_never_written_failure_loses_its_proof_as_an_unknown_unavailable_break() -> None:
    proven = CallFailed.interrupted(
        Interruption.before_accepted(StreamBreak.never_written("nobody home"))
    )
    unproven = proven.without_proof_of_nothing_written()
    assert (unproven.code, unproven.executed) == (OutcomeCode.UNAVAILABLE, Executed.UNKNOWN)
    assert break_of(unproven).kind is _Break.RPC
    assert break_of(unproven).code is RpcCode.UNAVAILABLE
    assert "stream Unavailable: nobody home" in why(unproven)


def test_a_failure_that_claims_nothing_is_the_same_without_proof_of_nothing_written() -> None:
    failed = CallFailed.interrupted(Interruption.before_accepted(CAUSE))
    assert failed.without_proof_of_nothing_written() is failed


@pytest.mark.parametrize(
    ("interruption", "expected", "text"),
    [
        (
            Interruption.before_accepted(CAUSE),
            (OutcomeCode.UNAVAILABLE, Executed.UNKNOWN, RejectReason.UNSPECIFIED, ""),
            (
                "the call's stream broke before Ostrel accepted the call, which may have "
                "admitted it already: the gateway closed the call's stream without a final frame"
            ),
        ),
        (
            Interruption.reattach(CAUSE),
            (OutcomeCode.UNAVAILABLE, Executed.UNKNOWN, RejectReason.UNSPECIFIED, ""),
            (
                "the sdk could not re-attach to the accepted call: the gateway closed the call's "
                "stream without a final frame"
            ),
        ),
        (
            Interruption.attach_unauthenticated(AssertionEmptyError(Path("/a"))),
            (OutcomeCode.UNAVAILABLE, Executed.UNKNOWN, RejectReason.UNSPECIFIED, ""),
            (
                "the sdk could not attach to the accepted call: the caller has no access token: "
                "the client assertion in `/a` is empty"
            ),
        ),
        (
            Interruption.stream_lost(CAUSE),
            (OutcomeCode.STREAM_INTERRUPTED, Executed.UNKNOWN, RejectReason.UNSPECIFIED, ""),
            (
                "the call's stream broke, and a streaming call is never recovered: the gateway "
                "closed the call's stream without a final frame"
            ),
        ),
        (
            Interruption.deadline_passed(),
            (OutcomeCode.DEADLINE_EXCEEDED, Executed.UNKNOWN, RejectReason.UNSPECIFIED, ""),
            "the call's deadline passed while the sdk was re-attaching to it",
        ),
        (
            Interruption.protocol(VIOLATION),
            (OutcomeCode.INTERNAL, Executed.UNKNOWN, RejectReason.UNSPECIFIED, ""),
            "the gateway broke the call protocol: the gateway accepted the call twice",
        ),
        (
            Interruption.unauthenticated(AssertionEmptyError(Path("/a"))),
            (OutcomeCode.REJECTED, Executed.NO, RejectReason.UNAUTHENTICATED, ""),
            "the caller has no access token: the client assertion in `/a` is empty",
        ),
        (
            Interruption.invalid_request("the key is empty"),
            (OutcomeCode.REJECTED, Executed.NO, RejectReason.INVALID_ARGUMENT, ""),
            "the sdk refused the request before sending it: the key is empty",
        ),
        (
            Interruption.unreadable_response("it does not decode", Executed.YES),
            (OutcomeCode.INTERNAL, Executed.YES, RejectReason.UNSPECIFIED, "INVALID_RESPONSE"),
            "the result the responder sent cannot be read: it does not decode",
        ),
        (
            Interruption.undeclared_error("acme.Odd", Executed.NO),
            (
                OutcomeCode.RESPONDER_FAILED,
                Executed.NO,
                RejectReason.UNSPECIFIED,
                "UNDECLARED_ERROR",
            ),
            "the responder reported `acme.Odd`, which the op does not declare",
        ),
    ],
)
def test_an_interruption_ends_a_call_the_way_the_rust_sdk_ends_it(
    interruption: Interruption,
    expected: tuple[OutcomeCode, Executed, RejectReason, str],
    text: str,
) -> None:
    code, executed, reject, detail_code = expected
    failure = CallFailed.interrupted(interruption)
    assert (failure.code, failure.executed, failure.reject_reason) == (code, executed, reject)
    assert (failure.detail_code, failure.attempts, failure.retry_after) == (detail_code, 0, None)
    assert failure.interruption is interruption
    assert failure.detail == text
    assert str(failure) == f"the call ended {code.name}, executed {executed.name}"
    assert isinstance(failure, Exception)


@pytest.mark.parametrize(
    ("cause", "text"),
    [
        (
            StreamBreak.rpc(RpcCode.UNAVAILABLE, "gone"),
            "the gateway ended the call's stream Unavailable: gone",
        ),
        (StreamBreak.no_node_answered(), "no node answered within the time an attempt is given"),
        (StreamBreak.closed(), "the gateway closed the call's stream without a final frame"),
        (
            StreamBreak.silent(90),
            "the call's stream carried no frame for 90s, so the gateway serving it is gone",
        ),
        (StreamBreak.moved("draining"), "the node serving the call moved it elsewhere: draining"),
    ],
)
def test_a_stream_that_broke_says_how(cause: StreamBreak, text: str) -> None:
    assert cause.message == text
    assert str(cause) == text


@pytest.mark.parametrize(
    ("violation", "subject", "text"),
    [
        (Violation.EMPTY_FRAME, "", "a server frame of the call's stream carries no frame"),
        (
            Violation.UNEXPECTED_FRAME,
            ServerFrameKind.ITEM.value,
            "the call's stream carried an item, which a call of its kind is never sent",
        ),
        (
            Violation.BEFORE_ACCEPTED,
            ServerFrameKind.PROGRESS.value,
            "the call's stream carried progress before Ostrel accepted the call",
        ),
        (
            Violation.PROGRESS_OUT_OF_RANGE,
            "101",
            "the call reports progress of 101 percent, which is more than a hundred",
        ),
        (Violation.BRANCH_WITHOUT_OUTCOME, "eu", "the branch `eu` of the call carries no outcome"),
        (Violation.BRANCH_REPEATED, "eu", "one stream of the call carried the branch `eu` twice"),
        (
            Violation.BRANCH_CHANGED,
            "eu",
            "a stream of the call carried the branch `eu` with another result than before",
        ),
        (
            Violation.BRANCH_NOT_IN_FINAL,
            "eu",
            "the call's stream carried the branch `eu`, which its final frame does not list",
        ),
        (
            Violation.BRANCH_DIFFERS_FROM_FINAL,
            "eu",
            "the call's final frame lists the branch `eu` with another result than its frame",
        ),
        (
            Violation.PAYLOAD_ON_A_STREAM_END,
            "",
            "the final frame of a call that answers in items carries a payload",
        ),
        (Violation.ACCEPTED_TWICE, "", "the gateway accepted the call twice"),
        (
            Violation.ACCEPTED_AFTER_BRANCH,
            "",
            "the gateway accepted the call after it sent a branch of it",
        ),
        (
            Violation.ATTACHED_ANOTHER_CALL,
            "c1",
            "the gateway attached the caller to `c1`, which is another call",
        ),
        (
            Violation.COMPLETED_BEFORE_ACCEPTED,
            "",
            "the call's stream completed the call before Ostrel accepted it",
        ),
        (
            Violation.ACCEPTED_NOT_A_CALL_ID,
            "x",
            "the call `x` the gateway accepted is no call id",
        ),
        (
            Violation.ACCEPTED_WITHOUT_DEADLINE,
            "",
            "the call the gateway accepted carries no deadline",
        ),
        (
            Violation.ACCEPTED_DEADLINE_NOT_A_TIME,
            "",
            "the deadline of the call the gateway accepted is no point in time",
        ),
        (Violation.FINAL_WITHOUT_OUTCOME, "", "its final frame carries no outcome"),
        (
            Violation.APP_ERROR_WITHOUT_ERROR,
            "",
            "its final frame reports an error the op declares and no error",
        ),
        (
            Violation.OUTCOME_UNREADABLE,
            "",
            "its final frame reports an outcome this sdk cannot read",
        ),
        (
            Violation.STATUS_CALL_NOT_A_CALL_ID,
            "x",
            "the gateway reports the status of a call whose id `x` is no call id",
        ),
        (
            Violation.STATUS_OP_NOT_AN_OP_ID,
            "x",
            "the call `x` the gateway reports the status of is of no op id",
        ),
        (
            Violation.STATUS_DEADLINE_NOT_A_TIME,
            "",
            "the deadline of the call the gateway reports the status of is no point in time",
        ),
        (
            Violation.STATUS_STATE_UNREADABLE,
            "",
            "the gateway reports a call in a state this sdk cannot read",
        ),
    ],
)
def test_a_gateway_that_broke_the_protocol_says_how(
    violation: Violation, subject: str, text: str
) -> None:
    broken = ProtocolViolation(violation, subject)
    assert broken.message == text
    assert str(broken) == text


def test_every_kind_of_frame_has_the_words_the_rust_sdk_uses_for_it() -> None:
    assert {kind.name: kind.value for kind in ServerFrameKind} == {
        "ACCEPTED": "an accepted call",
        "ITEM": "an item",
        "CREDITS": "credits",
        "PROGRESS": "progress",
        "BRANCH": "a branch result",
        "FINAL": "a final frame",
        "MOVED": "a moved call",
        "KEEPALIVE": "a keepalive",
    }
