"""What a generated stub declares: its ops, its errors, and the reading of how a call ended."""

from __future__ import annotations

import pytest

from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.ops import (
    BroadcastOp,
    ChannelOp,
    Declared,
    DeclaredError,
    KeyField,
    Op,
    RequestStreamOp,
    StreamRequestOp,
    UnaryOp,
    result_of,
)
from ostrel.outcome import (
    CallFailed,
    Executed,
    OutcomeCode,
    ReportedError,
    Response,
)
from support.ops import HASH, OP, CreateError, OutOfStockError, op_of


def test_an_op_is_what_its_stub_says_of_it_and_nothing_it_leaves_out() -> None:
    op = op_of()
    assert (op.id, op.content_hash, op.request_type_name) == (
        OP,
        HASH,
        "acme.orders.v1.CreateRequest",
    )
    assert (op.request, op.response, op.errors) == (pb.Item, pb.Item, (OutOfStockError,))
    assert (op.at_least_once, op.keying, op.key_field) == (False, None, None)
    assert (op.targets_group, op.deprecated) == (False, False)


def test_an_op_is_built_by_keywords_only() -> None:
    with pytest.raises(TypeError):
        UnaryOp(OP, HASH)  # type: ignore[call-arg]


def test_every_pattern_of_exchange_has_its_own_op_class() -> None:
    classes: tuple[type[Op[pb.Item, pb.Item, CreateError]], ...] = (
        BroadcastOp,
        RequestStreamOp,
        StreamRequestOp,
        ChannelOp,
        UnaryOp,
    )
    assert len(set(classes)) == 5
    for kind in classes:
        op = kind(
            id=OP,
            content_hash=HASH,
            request_type_name="r",
            request=pb.Item,
            response=pb.Item,
            errors=(),
        )
        assert (type(op), op.id) == (kind, OP)


def test_a_key_field_names_its_path_and_tells_whether_a_request_leaves_it_empty() -> None:
    field: KeyField[pb.Item] = KeyField(
        path="payload", is_empty=lambda request: request.payload == b""
    )
    assert field.path == "payload"
    assert field.is_empty(pb.Item()) is True
    assert field.is_empty(pb.Item(payload=b"k")) is False


def test_a_declared_error_carries_its_message_and_what_the_responder_said_of_it() -> None:
    error = OutOfStockError(pb.Progress(message="none left"), message="sold out", retryable=True)
    assert error.payload == pb.Progress(message="none left")
    assert (error.message, error.retryable, error.executed) == (
        "sold out",
        True,
        Executed.UNSPECIFIED,
    )
    assert isinstance(error, CreateError)
    assert isinstance(error, DeclaredError)
    assert isinstance(error, Declared)
    assert isinstance(error, Exception)
    assert str(error) == "sold out"


def test_a_declared_error_with_no_text_says_which_error_it_is() -> None:
    assert str(OutOfStockError(pb.Progress())) == "acme.orders.v1.OutOfStock"


def test_a_declared_error_that_was_executed_says_so() -> None:
    assert OutOfStockError(pb.Progress(), executed=Executed.NO).executed is Executed.NO


def test_a_response_is_decoded_into_the_message_of_the_op() -> None:
    assert result_of(op_of(), Response(pb.Item(seq=7).SerializeToString())) == pb.Item(seq=7)


def test_a_response_that_does_not_decode_is_an_unreadable_one_that_was_executed() -> None:
    with pytest.raises(CallFailed) as raised:
        result_of(op_of(), Response(b"\xff\xff\xff"))
    failure = raised.value
    assert (failure.code, failure.executed) == (OutcomeCode.INTERNAL, Executed.YES)
    assert failure.detail_code == "INVALID_RESPONSE"
    assert failure.detail.startswith(
        "the result the responder sent cannot be read: the response does not decode: "
    )


def test_a_declared_error_is_raised_as_the_class_the_op_declares_for_it() -> None:
    reported = ReportedError(
        "acme.orders.v1.OutOfStock",
        pb.Progress(message="none").SerializeToString(),
        retryable=True,
        message="sold out",
        executed=Executed.NO,
    )
    with pytest.raises(OutOfStockError) as raised:
        result_of(op_of(), reported)
    error = raised.value
    assert error.payload == pb.Progress(message="none")
    assert (error.message, error.retryable, error.executed) == ("sold out", True, Executed.NO)


def test_an_error_the_op_does_not_declare_ends_the_call_responder_failed() -> None:
    with pytest.raises(CallFailed) as raised:
        result_of(op_of(), ReportedError("acme.Odd", b"", executed=Executed.YES))
    failure = raised.value
    assert (failure.code, failure.executed) == (OutcomeCode.RESPONDER_FAILED, Executed.YES)
    assert failure.detail_code == "UNDECLARED_ERROR"
    assert failure.detail == "the responder reported `acme.Odd`, which the op does not declare"


def test_a_declared_error_that_does_not_decode_keeps_whether_the_op_ran() -> None:
    reported = ReportedError("acme.orders.v1.OutOfStock", b"\xff\xff\xff", executed=Executed.NO)
    with pytest.raises(CallFailed) as raised:
        result_of(op_of(), reported)
    failure = raised.value
    assert (failure.code, failure.executed) == (OutcomeCode.INTERNAL, Executed.NO)
    assert failure.detail_code == "INVALID_RESPONSE"
    assert "the error `acme.orders.v1.OutOfStock` does not decode: " in failure.detail


def test_a_call_that_failed_raises_its_failure_as_it_is() -> None:
    failure = CallFailed(OutcomeCode.UNAVAILABLE, Executed.UNKNOWN)
    with pytest.raises(CallFailed) as raised:
        result_of(op_of(), failure)
    assert raised.value is failure
