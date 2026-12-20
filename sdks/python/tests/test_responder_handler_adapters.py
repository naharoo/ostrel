from __future__ import annotations

from typing import TYPE_CHECKING

import pytest

from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.responder.adapters import unary_handler
from ostrel.responder.handled import CancelReported, DeclaredReply, Response, Undeclared
from ostrel.responder.handler_error import HandlerCancelled, UndeclaredError
from support.aio import async_test
from support.ctx_kit import made
from support.ops import OP, OutOfStockError, op_of

if TYPE_CHECKING:
    from ostrel.responder.ctx import Ctx

DATABASE_FAILED = "the database failed"
NOTHING_WORKED = "nothing worked"
REQUEST = pb.Item(payload=b"in").SerializeToString()


async def run(method: object, payload: bytes = REQUEST) -> object:
    handler = unary_handler(op_of(), method)  # type: ignore[arg-type]
    return await handler.run(made()[0], payload)


@async_test
async def test_a_unary_handler_serves_its_op_and_is_no_stream() -> None:
    async def method(_ctx: Ctx, _request: pb.Item) -> pb.Item:
        return pb.Item()

    handler = unary_handler(op_of(), method)
    assert handler.op == OP
    assert handler.stream_kind is None


@async_test
async def test_the_request_is_decoded_and_the_response_encoded() -> None:
    seen: list[object] = []

    async def method(ctx: Ctx, request: pb.Item) -> pb.Item:
        seen.extend([ctx, request])
        return pb.Item(payload=request.payload + b"!")

    handler = unary_handler(op_of(), method)
    ctx = made()[0]
    assert await handler.run(ctx, REQUEST) == Response(pb.Item(payload=b"in!").SerializeToString())
    assert seen == [ctx, pb.Item(payload=b"in")]


@async_test
async def test_a_request_that_does_not_decode_is_an_error_the_op_does_not_declare() -> None:
    async def method(_ctx: Ctx, _request: pb.Item) -> pb.Item:
        raise AssertionError

    handled = await run(method, b"\xff\xff\xff")
    assert isinstance(handled, Undeclared)
    assert handled.description.startswith("the request does not decode: ")


@async_test
async def test_a_declared_error_is_reported_with_its_payload_retry_and_message() -> None:
    async def method(_ctx: Ctx, _request: pb.Item) -> pb.Item:
        raise OutOfStockError(pb.Progress(percent=7, message="m"), message="sorry", retryable=True)

    assert await run(method) == DeclaredReply(
        type_name="acme.orders.v1.OutOfStock",
        payload=pb.Progress(percent=7, message="m").SerializeToString(),
        retryable=True,
        message="sorry",
    )


@async_test
async def test_a_declared_error_is_not_retryable_and_has_no_message_unless_said() -> None:
    async def method(_ctx: Ctx, _request: pb.Item) -> pb.Item:
        raise OutOfStockError(pb.Progress())

    handled = await run(method)
    assert isinstance(handled, DeclaredReply)
    assert (handled.retryable, handled.message) == (False, "")


@async_test
async def test_an_error_of_a_type_the_op_does_not_declare_is_never_sent_as_declared() -> None:
    class OtherError(OutOfStockError):
        pass

    async def method(_ctx: Ctx, _request: pb.Item) -> pb.Item:
        raise OtherError(pb.Progress())

    plain = unary_handler(op_of(errors=()), method)
    handled = await plain.run(made()[0], REQUEST)
    assert handled == Undeclared("the op does not declare the error `acme.orders.v1.OutOfStock`")


@async_test
async def test_the_undeclared_error_a_handler_raises_is_described_with_its_causes() -> None:
    async def method(_ctx: Ctx, _request: pb.Item) -> pb.Item:
        try:
            raise ConnectionError("refused")  # noqa: TRY301
        except ConnectionError as cause:
            raise UndeclaredError(DATABASE_FAILED) from cause

    assert await run(method) == Undeclared("the database failed: refused")


@async_test
async def test_an_undeclared_error_with_no_cause_is_its_message() -> None:
    async def method(_ctx: Ctx, _request: pb.Item) -> pb.Item:
        raise UndeclaredError(NOTHING_WORKED)

    assert await run(method) == Undeclared("nothing worked")


@async_test
async def test_a_handler_that_raises_the_cancelled_error_reports_a_cancellation() -> None:
    async def method(ctx: Ctx, _request: pb.Item) -> pb.Item:
        raise ctx.cancelled_error()

    assert await run(method) == CancelReported()


@async_test
async def test_any_other_exception_is_a_panic_which_the_attempt_reports() -> None:
    async def method(_ctx: Ctx, _request: pb.Item) -> pb.Item:
        raise RuntimeError("boom")

    with pytest.raises(RuntimeError, match="boom"):
        await run(method)


def test_the_cancelled_error_and_the_undeclared_error_are_two_exceptions() -> None:
    assert not issubclass(HandlerCancelled, UndeclaredError)
    assert not issubclass(UndeclaredError, HandlerCancelled)


@async_test
async def test_a_cause_with_no_message_is_named_by_its_type() -> None:
    async def method(_ctx: Ctx, _request: pb.Item) -> pb.Item:
        try:
            raise ConnectionError  # noqa: TRY301
        except ConnectionError as cause:
            raise UndeclaredError(DATABASE_FAILED) from cause

    assert await run(method) == Undeclared("the database failed: ConnectionError")
