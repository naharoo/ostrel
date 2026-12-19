from __future__ import annotations

import pytest

from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.responder.handled import (
    CancelReported,
    DeclaredReply,
    Response,
    Undeclared,
)
from ostrel.responder.ids import AttemptRef
from ostrel.responder.reported import Failed, reported_of, to_wire

CALL = "c_0192e0a0-7b3c-7000-8000-000000000001"
ATTEMPT = AttemptRef(CALL, "", 2)


def wire_attempt() -> pb.AttemptRef:
    return pb.AttemptRef(call_id=CALL, branch="", attempt=2)


def test_a_response_is_reported_as_the_payload_of_the_attempt() -> None:
    assert to_wire(reported_of(Response(b"done")), ATTEMPT) == pb.Result(
        ref=wire_attempt(), payload=b"done"
    )


def test_a_declared_error_is_reported_with_its_type_payload_retryability_and_message() -> None:
    reply = DeclaredReply("acme.OutOfStock", b"\x01", retryable=True, message="none left")
    assert to_wire(reported_of(reply), ATTEMPT) == pb.Result(
        ref=wire_attempt(),
        app_error=pb.AppError(
            type="acme.OutOfStock", payload=b"\x01", retryable=True, message="none left"
        ),
    )


def test_a_declared_error_is_not_retryable_and_has_no_message_until_the_handler_says_so() -> None:
    reply = DeclaredReply("acme.OutOfStock", b"")
    assert (reply.retryable, reply.message) == (False, "")


def test_a_cancellation_a_handler_returned_is_the_cancel_acknowledgement_of_its_attempt() -> None:
    assert to_wire(reported_of(CancelReported()), ATTEMPT) == pb.Result(
        ref=wire_attempt(), cancelled=pb.CancelAck()
    )


def test_an_undeclared_error_is_a_failure_that_says_nothing_of_the_error() -> None:
    result = to_wire(reported_of(Undeclared("the secret the handler knew")), ATTEMPT)
    assert result.failure.detail == "the handler failed with an error the op does not declare"
    assert result.failure.detail_code == "UNDECLARED_ERROR"
    assert "secret" not in str(result)


@pytest.mark.parametrize(
    ("failed", "detail", "code"),
    [
        (Failed.PANICKED, "the handler panicked", ""),
        (
            Failed.UNDECLARED,
            "the handler failed with an error the op does not declare",
            "UNDECLARED_ERROR",
        ),
        (
            Failed.DRAIN_TIMEOUT,
            "the responder stopped before the handler finished",
            "DRAIN_TIMEOUT",
        ),
        (Failed.NO_HANDLER, "the responder serves no handler for the op", ""),
        (Failed.UNREADABLE_INVOCATION, "the responder cannot read the invocation", ""),
        (
            Failed.UNKNOWN_REGISTRATION,
            "the responder holds no registration of the invocation",
            "",
        ),
        (
            Failed.WRONG_PATTERN,
            "the handler of the op serves another exchange pattern than the invocation",
            "",
        ),
    ],
)
def test_every_failure_has_the_detail_and_the_detail_code_of_its_own(
    failed: Failed, detail: str, code: str
) -> None:
    result = to_wire(failed, ATTEMPT)
    assert (result.failure.detail, result.failure.detail_code) == (detail, code)
    assert result.ref == wire_attempt()
