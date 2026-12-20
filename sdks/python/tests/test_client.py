"""A call made through the client: what it sends, what it answers, and how it ends."""

from __future__ import annotations

import asyncio
from typing import TYPE_CHECKING

import pytest

from ostrel.call import CancelReasonError
from ostrel.conversation import Progress
from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.gateway_rpcs import RpcFailed
from ostrel.outcome import CallFailed, CallState, Executed, OutcomeCode, RpcCode, Violation
from support import gateway as g
from support.aio import async_test, bounded
from support.ops import OP, OutOfStockError, item_bytes, keyed_op, op_of
from support.outcomes import violation_of
from support.peer import ScriptedPeer
from support.wired import Wired

if TYPE_CHECKING:
    from ostrel.handle import CallHandle

REQUEST = pb.Item(payload=b"order")


@async_test
async def test_a_call_sends_what_the_stub_declares_and_answers_the_response_decoded() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        calling = asyncio.ensure_future(wired.ostrel().call(op_of(), REQUEST))
        invocation = await (await wired.node()).invoke()
        header = invocation.header
        assert (header.op, header.payload, header.type_name) == (
            OP,
            REQUEST.SerializeToString(),
            "acme.orders.v1.CreateRequest",
        )
        assert header.descriptor_hash.startswith("sha256:")
        assert header.client_request_id != ""
        invocation.accept()
        invocation.send(g.final(payload=item_bytes(seq=7)))
        assert await bounded("the response", calling) == pb.Item(seq=7)


@async_test
async def test_a_call_made_with_options_sends_them_in_its_header() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        calling = asyncio.ensure_future(
            wired.ostrel().call(
                op_of(keying="header"),
                REQUEST,
                timeout=5.5,
                on_behalf_of="user-token",
                metadata={"tenant": "acme"},
                idempotency_key="k-1",
            )
        )
        invocation = await (await wired.node()).invoke()
        header = invocation.header
        assert (header.timeout.seconds, header.timeout.nanos) == (5, 500_000_000)
        assert (header.on_behalf_of, header.idempotency_key) == ("user-token", "k-1")
        assert dict(header.metadata) == {"tenant": "acme"}
        invocation.accept()
        invocation.send(g.final())
        await bounded("the response", calling)


@async_test
async def test_a_call_no_one_can_make_is_refused_before_anything_is_sent() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        with pytest.raises(CallFailed) as raised:
            await bounded("the refusal", wired.ostrel().call(op_of(), REQUEST, timeout=-1.0))
        assert (raised.value.code, raised.value.executed) == (OutcomeCode.REJECTED, Executed.NO)
        assert wired.dials == 0


@async_test
async def test_an_error_the_op_declares_is_raised_as_its_class() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        calling = asyncio.ensure_future(wired.ostrel().call(op_of(), REQUEST))
        invocation = await (await wired.node()).invoke()
        invocation.accept()
        reported = pb.AppError(
            type=OutOfStockError.type_name,
            payload=pb.Progress(percent=3).SerializeToString(),
            message="none left",
            retryable=True,
        )
        invocation.send(g.final(pb.APP_ERROR, app_error=reported, executed=pb.NO))
        with pytest.raises(OutOfStockError) as raised:
            await bounded("the error", calling)
        assert raised.value.payload.percent == 3
        assert (raised.value.message, raised.value.retryable) == ("none left", True)
        assert raised.value.executed is Executed.NO


@async_test
async def test_a_call_the_gateway_ends_with_a_failure_raises_it() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        calling = asyncio.ensure_future(wired.ostrel().call(op_of(), REQUEST))
        invocation = await (await wired.node()).invoke()
        invocation.accept()
        invocation.send(g.final(pb.UNAVAILABLE, executed=pb.NO, detail="no responder"))
        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", calling)
        assert (raised.value.code, raised.value.executed) == (OutcomeCode.UNAVAILABLE, Executed.NO)
        assert raised.value.detail == "no responder"


@async_test
async def test_a_call_ended_at_admission_is_the_failure_the_final_frame_says() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        calling = asyncio.ensure_future(wired.ostrel().call(op_of(), REQUEST))
        invocation = await (await wired.node()).invoke()
        invocation.respond()
        invocation.send(g.final(pb.THROTTLED, executed=pb.NO))
        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", calling)
        assert raised.value.code is OutcomeCode.THROTTLED


@async_test
async def test_a_call_completed_before_it_was_accepted_is_a_broken_protocol() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        calling = asyncio.ensure_future(wired.ostrel().call(op_of(), REQUEST))
        invocation = await (await wired.node()).invoke()
        invocation.respond()
        invocation.send(g.final(payload=item_bytes()))
        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", calling)
        assert raised.value.code is OutcomeCode.INTERNAL
        assert violation_of(raised.value).kind is Violation.COMPLETED_BEFORE_ACCEPTED


@pytest.mark.parametrize(
    ("frame", "named", "kind"),
    [
        (g.progress(1), "progress", Violation.BEFORE_ACCEPTED),
        (g.item(), "an item", Violation.UNEXPECTED_FRAME),
        (g.credit_frame(), "credits", Violation.UNEXPECTED_FRAME),
        (g.branch_frame("eu"), "a branch result", Violation.BEFORE_ACCEPTED),
    ],
)
@async_test
async def test_a_frame_a_call_never_sends_before_it_is_accepted_is_a_violation(
    frame: pb.InvokeServerFrame, named: str, kind: Violation
) -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        calling = asyncio.ensure_future(wired.ostrel().call(op_of(), REQUEST))
        invocation = await (await wired.node()).invoke()
        invocation.respond()
        invocation.send(frame)
        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", calling)
        assert raised.value.code is OutcomeCode.INTERNAL
        assert violation_of(raised.value).kind is kind
        assert violation_of(raised.value).subject == named


@async_test
async def test_a_call_started_answers_the_handle_of_the_accepted_call() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        starting = asyncio.ensure_future(wired.ostrel().start(op_of(), REQUEST))
        invocation = await (await wired.node()).invoke()
        invocation.accept(attached=True, deprecated=True)
        handle: CallHandle[pb.Item] = await bounded("the handle", starting)
        assert (handle.call_id, handle.deadline) == (g.CALL, g.DEADLINE)
        assert (handle.attached, handle.is_deprecated) == (True, True)
        invocation.send(g.final(payload=item_bytes(seq=2)))
        assert await bounded("the result", handle.result()) == pb.Item(seq=2)


@async_test
async def test_a_call_started_that_ends_at_admission_raises_the_failure() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        starting = asyncio.ensure_future(wired.ostrel().start(op_of(), REQUEST))
        invocation = await (await wired.node()).invoke()
        invocation.respond()
        invocation.send(g.final(pb.REJECTED, executed=pb.NO))
        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", starting)
        assert raised.value.code is OutcomeCode.REJECTED


@async_test
async def test_the_reports_of_a_responder_reach_the_observer_in_order_and_once() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        seen: list[Progress] = []
        calling = asyncio.ensure_future(
            wired.ostrel().call(op_of(), REQUEST, on_progress=seen.append)
        )
        invocation = await (await wired.node()).invoke()
        invocation.accept()
        for frame in (g.progress(10, "a"), g.progress(10, "a"), g.progress(20, "b")):
            invocation.send(frame)
        invocation.send(g.final())
        await bounded("the response", calling)
        assert seen == [Progress(10, "a", None), Progress(20, "b", None)]


@async_test
async def test_a_protocol_violation_ends_the_call_with_it() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        calling = asyncio.ensure_future(wired.ostrel().call(op_of(), REQUEST))
        invocation = await (await wired.node()).invoke()
        invocation.accept()
        invocation.send(g.progress(101))
        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", calling)
        assert raised.value.code is OutcomeCode.INTERNAL


@async_test
async def test_a_response_that_does_not_decode_is_an_internal_failure() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        calling = asyncio.ensure_future(wired.ostrel().call(op_of(), REQUEST))
        invocation = await (await wired.node()).invoke()
        invocation.accept()
        invocation.send(g.final(payload=b"\xff\xff\xff"))
        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", calling)
        assert raised.value.code is OutcomeCode.INTERNAL
        assert raised.value.executed is Executed.YES


@async_test
async def test_a_call_that_may_run_twice_goes_with_one_generated_key() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        calling = asyncio.ensure_future(wired.ostrel().call(keyed_op(), REQUEST))
        invocation = await (await wired.node()).invoke()
        assert invocation.header.idempotency_key != ""
        invocation.accept()
        invocation.send(g.final())
        await bounded("the response", calling)


@async_test
async def test_a_cancel_by_call_id_answers_where_the_call_stands() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        cancelling = asyncio.ensure_future(wired.ostrel().cancel(g.CALL, "changed my mind"))
        seen = await bounded("the request", (await wired.node()).node.request())
        request = pb.CancelRequest.FromString(await seen.message())
        assert (request.WhichOneof("selector"), request.call_id, request.reason) == (
            "call_id",
            g.CALL,
            "changed my mind",
        )
        seen.respond()
        status = pb.CallStatus(call_id=g.CALL, op=OP, state=pb.RUNNING, cancel_requested=True)
        seen.send(pb.CancelResponse(status=status).SerializeToString())
        seen.finish(0)
        snapshot = await bounded("the snapshot", cancelling)
        assert (snapshot.state, snapshot.cancel_requested) == (CallState.RUNNING, True)


@async_test
async def test_a_cancel_by_key_names_the_op_and_the_key() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        cancelling = asyncio.ensure_future(wired.ostrel().cancel_by_key(op_of(), "k-1"))
        seen = await bounded("the request", (await wired.node()).node.request())
        request = pb.CancelRequest.FromString(await seen.message())
        assert request.WhichOneof("selector") == "key"
        assert (request.key.op, request.key.idempotency_key, request.reason) == (OP, "k-1", "")
        seen.finish(RpcCode.NOT_FOUND.value, "no call")
        with pytest.raises(RpcFailed) as raised:
            await bounded("the refusal", cancelling)
        assert raised.value.refusal == (RpcCode.NOT_FOUND, "no call")


@async_test
async def test_a_cancel_reason_too_long_is_refused_before_it_is_sent() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        with pytest.raises(CancelReasonError):
            await bounded("the refusal", wired.ostrel().cancel(g.CALL, "x" * 257))
        with pytest.raises(CancelReasonError):
            await bounded("the refusal", wired.ostrel().cancel_by_key(op_of(), "k", "x" * 257))
        assert wired.dials == 0


@pytest.mark.parametrize("include", [False, True])
@async_test
async def test_a_status_asks_for_the_result_only_when_told_to(include: bool) -> None:  # noqa: FBT001
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        asking = asyncio.ensure_future(wired.ostrel().call_status(g.CALL, include_result=include))
        seen = await bounded("the request", (await wired.node()).node.request())
        request = pb.GetCallRequest.FromString(await seen.message())
        assert (request.call_id, request.include_result) == (g.CALL, include)
        seen.respond()
        seen.send(pb.CallStatus(call_id=g.CALL, op=OP, state=pb.COMPLETED).SerializeToString())
        seen.finish(0)
        assert (await bounded("the snapshot", asking)).state is CallState.COMPLETED


@async_test
async def test_a_call_made_with_no_observer_reads_past_the_reports_of_its_responder() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        calling = asyncio.ensure_future(wired.ostrel().call(op_of(), REQUEST))
        invocation = await (await wired.node()).invoke()
        invocation.accept()
        invocation.send(g.progress(10))
        invocation.send(g.final(payload=item_bytes(seq=1)))
        assert await bounded("the response", calling) == pb.Item(seq=1)
