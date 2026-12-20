"""A call the gateway accepted: waited on through whatever breaks, and left or cancelled."""

from __future__ import annotations

import asyncio
from typing import TYPE_CHECKING

import h2.errors
import pytest

from ostrel import waits
from ostrel.call import CallIdError
from ostrel.conversation import Progress
from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.gateway_rpcs import RpcFailed
from ostrel.handle import _Again, retry_of
from ostrel.outcome import (
    CallFailed,
    Executed,
    OutcomeCode,
    ProtocolViolation,
    Response,
    RpcCode,
    Violation,
    _Why,
)
from support import gateway as g
from support.aio import async_test, bounded
from support.ops import OP, item_bytes, op_of
from support.outcomes import interruption_of, violation_of, why
from support.peer import ScriptedPeer
from support.wired import Wired

if TYPE_CHECKING:
    from ostrel.handle import CallHandle
    from support.gateway import GatewayNode, Invocation

REQUEST = pb.Item(payload=b"order")
BACKOFF = 0.1


async def started(
    wired: Wired,
) -> tuple[asyncio.Future[CallHandle[pb.Item]], Invocation, GatewayNode]:
    starting = asyncio.ensure_future(wired.ostrel().start(op_of(), REQUEST))
    node = await wired.node()
    invocation = await node.invoke()
    invocation.accept()
    return starting, invocation, node


async def reattached(wired: Wired, node: GatewayNode, *, failures: int = 1) -> Invocation:
    """The attach that follows a break, once the wait the backoff drew has passed."""
    await wired.clock.until_asleep(waits.REATTACH_BACKOFF)
    wired.clock.advance(BACKOFF * 2 ** (failures - 1))
    return await node.attach()


@async_test
async def test_a_stream_that_closes_is_replaced_by_an_attach_with_the_time_left() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        starting, invocation, node = await started(wired)
        handle = await bounded("the handle", starting)
        waiting = asyncio.ensure_future(handle.result())
        invocation.end(0)
        attach = await reattached(wired, node)
        assert attach.attached.call_id == g.CALL
        assert attach.attached.expected_op == ""
        assert (attach.attached.timeout.seconds, attach.attached.timeout.nanos) == (59, 900_000_000)
        attach.accept()
        attach.send(g.final(payload=item_bytes(seq=3)))
        assert await bounded("the result", waiting) == pb.Item(seq=3)


@async_test
async def test_a_report_the_new_stream_repeats_is_handed_over_once() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        seen: list[Progress] = []
        starting = asyncio.ensure_future(
            wired.ostrel().start(op_of(), REQUEST, on_progress=seen.append)
        )
        node = await wired.node()
        invocation = await node.invoke()
        invocation.accept()
        handle = await bounded("the handle", starting)
        waiting = asyncio.ensure_future(handle.result())
        invocation.send(g.progress(10, "half"))
        invocation.end(0)
        attach = await reattached(wired, node)
        attach.accept()
        attach.send(g.progress(10, "half"))
        attach.send(g.progress(30, "more"))
        attach.send(g.final())
        await bounded("the result", waiting)
        assert seen == [Progress(10, "half", None), Progress(30, "more", None)]


@async_test
async def test_every_break_widens_the_window_the_next_attach_waits() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        starting, invocation, node = await started(wired)
        waiting = asyncio.ensure_future((await bounded("the handle", starting)).result())
        invocation.end(0)
        second = await reattached(wired, node, failures=1)
        second.accept()
        second.end(0)
        third = await reattached(wired, node, failures=2)
        third.accept()
        third.send(g.final())
        await bounded("the result", waiting)
        assert wired.clock.ended(waits.REATTACH_BACKOFF) == 2


@async_test
async def test_a_wait_is_never_longer_than_the_time_the_call_has_left() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        starting = asyncio.ensure_future(wired.ostrel().start(op_of(), REQUEST))
        node = await wired.node()
        invocation = await node.invoke()
        invocation.accept(deadline=wired.clock.wall() + 0.05)
        waiting = asyncio.ensure_future((await bounded("the handle", starting)).result())
        invocation.end(0)
        await wired.clock.until_asleep(waits.REATTACH_BACKOFF)
        wired.clock.advance(0.05)
        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", waiting)
        assert raised.value.code is OutcomeCode.DEADLINE_EXCEEDED
        assert peer.connections_made() == 1


@async_test
async def test_a_deadline_that_passes_while_waiting_to_re_attach_is_a_deadline_failure() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        starting, invocation, _node = await started(wired)
        waiting = asyncio.ensure_future((await bounded("the handle", starting)).result())
        invocation.end(0)
        await wired.clock.until_asleep(waits.REATTACH_BACKOFF)
        wired.clock.advance(60.0)
        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", waiting)
        assert raised.value.code is OutcomeCode.DEADLINE_EXCEEDED
        assert raised.value.executed is Executed.UNKNOWN


@async_test
async def test_a_re_attach_no_node_answers_is_given_up_and_tried_again() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        starting, invocation, node = await started(wired)
        waiting = asyncio.ensure_future((await bounded("the handle", starting)).result())
        invocation.end(0)
        await reattached(wired, node)
        await wired.clock.until_asleep(waits.RPC_ATTEMPT)
        wired.clock.advance(10.0)
        await wired.clock.until_asleep(waits.REATTACH_BACKOFF)
        wired.clock.advance(BACKOFF * 2)
        attach = await (await wired.node()).attach()
        attach.accept()
        attach.send(g.final())
        await bounded("the result", waiting)
        assert peer.connections_made() == 2


@async_test
async def test_a_re_attach_refused_with_a_transient_status_is_tried_again() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        starting, invocation, node = await started(wired)
        waiting = asyncio.ensure_future((await bounded("the handle", starting)).result())
        invocation.end(0)
        first = await reattached(wired, node)
        first.end(RpcCode.UNAVAILABLE.value, "draining")
        second = await reattached(wired, node, failures=2)
        second.accept()
        second.send(g.final())
        await bounded("the result", waiting)


@pytest.mark.parametrize("code", [RpcCode.NOT_FOUND, RpcCode.PERMISSION_DENIED])
@async_test
async def test_a_re_attach_refused_for_good_ends_the_call_with_the_refusal(
    code: RpcCode,
) -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        starting, invocation, node = await started(wired)
        waiting = asyncio.ensure_future((await bounded("the handle", starting)).result())
        invocation.end(0)
        (await reattached(wired, node)).end(code.value, "gone")
        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", waiting)
        assert raised.value.code is OutcomeCode.UNAVAILABLE
        assert interruption_of(raised.value).why is _Why.REATTACH
        assert code.debug_name in why(raised.value)


@async_test
async def test_a_re_attach_with_no_token_ends_the_call_unauthenticated() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        starting, invocation, node = await started(wired)
        waiting = asyncio.ensure_future((await bounded("the handle", starting)).result())
        wired.tokens.renew()
        wired.issued.failure = g.empty_assertion()
        invocation.end(0)
        await wired.clock.until_asleep(waits.REATTACH_BACKOFF)
        wired.clock.advance(BACKOFF)
        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", waiting)
        assert raised.value.code is OutcomeCode.UNAVAILABLE
        assert interruption_of(raised.value).why is _Why.ATTACH_UNAUTHENTICATED
        assert node.node.unread_requests() == 0


@async_test
async def test_a_re_attach_that_cannot_be_read_ends_the_call_with_a_violation() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        starting, invocation, node = await started(wired)
        waiting = asyncio.ensure_future((await bounded("the handle", starting)).result())
        invocation.end(0)
        attach = await reattached(wired, node)
        attach.respond()
        attach.send(g.accepted("nope"))
        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", waiting)
        assert raised.value.code is OutcomeCode.INTERNAL


@pytest.mark.parametrize(
    ("second", "named"),
    [
        (g.accepted, Violation.ACCEPTED_TWICE),
        (lambda: g.accepted(g.OTHER_CALL), Violation.ATTACHED_ANOTHER_CALL),
    ],
)
@async_test
async def test_a_stream_that_accepts_a_call_twice_or_another_call_is_never_read(
    second: object, named: Violation
) -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        starting, invocation, node = await started(wired)
        waiting = asyncio.ensure_future((await bounded("the handle", starting)).result())
        if named is Violation.ACCEPTED_TWICE:
            invocation.send(second())  # type: ignore[operator]
        else:
            invocation.end(0)
            attach = await reattached(wired, node)
            attach.respond()
            attach.send(second())  # type: ignore[operator]
        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", waiting)
        assert raised.value.code is OutcomeCode.INTERNAL
        assert violation_of(raised.value).kind is named


@async_test
async def test_a_branch_on_a_call_that_answers_one_result_is_a_violation() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        starting, invocation, _node = await started(wired)
        waiting = asyncio.ensure_future((await bounded("the handle", starting)).result())
        invocation.send(g.branch_frame("eu"))
        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", waiting)
        assert raised.value.code is OutcomeCode.INTERNAL
        assert violation_of(raised.value).kind is Violation.UNEXPECTED_FRAME
        assert violation_of(raised.value).subject == "a branch result"


@async_test
async def test_a_moved_call_is_followed_to_the_node_that_has_it() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        starting, invocation, node = await started(wired)
        waiting = asyncio.ensure_future((await bounded("the handle", starting)).result())
        invocation.send(g.moved("draining"))
        attach = await reattached(wired, node)
        attach.accept()
        attach.send(g.final())
        await bounded("the result", waiting)


@async_test
async def test_a_handle_that_detaches_tells_the_gateway_and_the_call_goes_on() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        starting, invocation, _node = await started(wired)
        handle = await bounded("the handle", starting)
        detaching = asyncio.ensure_future(handle.detach())
        frame = pb.InvokeClientFrame.FromString(await invocation.stream.message())
        assert frame.WhichOneof("frame") == "detach"
        invocation.end(0)
        await bounded("the detach", detaching)


@async_test
async def test_a_handle_cancels_its_call_with_a_reason_over_a_rpc_of_its_own() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        starting, invocation, node = await started(wired)
        handle = await bounded("the handle", starting)
        cancelling = asyncio.ensure_future(handle.cancel("not needed"))
        seen = await bounded("the request", node.node.request())
        request = pb.CancelRequest.FromString(await seen.message())
        assert (request.call_id, request.reason) == (g.CALL, "not needed")
        seen.respond()
        status = pb.CallStatus(call_id=g.CALL, op=OP, state=pb.RUNNING, cancel_requested=True)
        seen.send(pb.CancelResponse(status=status).SerializeToString())
        seen.finish(0)
        assert (await bounded("the snapshot", cancelling)).cancel_requested
        invocation.send(g.final(pb.CANCELLED, executed=pb.UNKNOWN))
        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", handle.result())
        assert raised.value.code is OutcomeCode.CANCELLED


@async_test
async def test_attaching_names_the_call_and_the_op_it_must_be_of() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        attaching = asyncio.ensure_future(wired.ostrel().attach(op_of(), g.CALL, timeout=30.0))
        attach = await (await wired.node()).attach()
        assert attach.attached.call_id == g.CALL
        assert attach.attached.expected_op == OP
        assert (attach.attached.timeout.seconds, attach.attached.timeout.nanos) == (30, 0)
        attach.accept()
        attachment = await bounded("the attachment", attaching)
        assert attachment.handle is not None
        assert attachment.completion is None
        attach.send(g.final(payload=item_bytes(seq=5)))
        assert await bounded("the result", attachment.result()) == pb.Item(seq=5)


@async_test
async def test_attaching_to_a_call_that_ended_answers_how_it_ended() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        attaching = asyncio.ensure_future(wired.ostrel().attach(op_of(), g.CALL))
        attach = await (await wired.node()).attach()
        assert not attach.attached.HasField("timeout")
        attach.respond()
        attach.send(g.final(payload=item_bytes(seq=9)))
        attachment = await bounded("the attachment", attaching)
        assert attachment.handle is None
        assert attachment.completion == Response(item_bytes(seq=9))
        assert await attachment.result() == pb.Item(seq=9)


@async_test
async def test_attaching_to_a_failed_call_raises_it_when_the_result_is_read() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        attaching = asyncio.ensure_future(wired.ostrel().attach(op_of(), g.CALL))
        attach = await (await wired.node()).attach()
        attach.respond()
        attach.send(g.final(pb.REJECTED, executed=pb.NO))
        attachment = await bounded("the attachment", attaching)
        with pytest.raises(CallFailed) as raised:
            await attachment.result()
        assert raised.value.code is OutcomeCode.REJECTED


@async_test
async def test_an_attach_the_gateway_answers_with_another_call_is_a_violation() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        attaching = asyncio.ensure_future(wired.ostrel().attach(op_of(), g.CALL))
        attach = await (await wired.node()).attach()
        attach.accept(g.OTHER_CALL)
        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", attaching)
        assert raised.value.code is OutcomeCode.INTERNAL
        assert violation_of(raised.value).kind is Violation.ATTACHED_ANOTHER_CALL


@async_test
async def test_an_attach_the_gateway_refuses_is_a_failure_before_a_stream() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        attaching = asyncio.ensure_future(wired.ostrel().attach(op_of(), g.CALL))
        (await (await wired.node()).attach()).end(RpcCode.NOT_FOUND.value, "no such call")
        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", attaching)
        assert raised.value.code is OutcomeCode.UNAVAILABLE


@async_test
async def test_an_attach_that_has_no_token_fails_as_an_attach_that_could_not_be_made() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        wired.issued.failure = g.empty_assertion()
        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", wired.ostrel().attach(op_of(), g.CALL))
        assert interruption_of(raised.value).why is _Why.ATTACH_UNAUTHENTICATED


@async_test
async def test_a_text_that_is_no_call_id_is_refused_before_anything_is_sent() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        with pytest.raises(CallIdError):
            await wired.ostrel().attach(op_of(), "nope")
        with pytest.raises(CallIdError):
            await wired.ostrel().cancel("nope")
        with pytest.raises(CallIdError):
            await wired.ostrel().call_status("nope")
        assert wired.dials == 0


@async_test
async def test_a_stream_the_peer_resets_after_the_call_was_accepted_is_re_attached() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        starting, invocation, node = await started(wired)
        waiting = asyncio.ensure_future((await bounded("the handle", starting)).result())
        invocation.stream.reset(h2.errors.ErrorCodes.INTERNAL_ERROR)
        attach = await reattached(wired, node)
        attach.accept()
        attach.send(g.final())
        await bounded("the result", waiting)


@async_test
async def test_a_call_whose_deadline_has_passed_is_not_re_attached_at_all() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        starting = asyncio.ensure_future(wired.ostrel().start(op_of(), REQUEST))
        invocation = await (await wired.node()).invoke()
        invocation.accept(deadline=wired.clock.wall() - 1.0)
        waiting = asyncio.ensure_future((await bounded("the handle", starting)).result())
        invocation.end(0)
        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", waiting)
        assert raised.value.code is OutcomeCode.DEADLINE_EXCEEDED
        assert wired.clock.started(waits.REATTACH_BACKOFF) == 0


@async_test
async def test_a_re_attach_that_outlasts_the_deadline_is_a_deadline_failure() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        starting = asyncio.ensure_future(wired.ostrel().start(op_of(), REQUEST))
        node = await wired.node()
        invocation = await node.invoke()
        invocation.accept(deadline=wired.clock.wall() + 5.0)
        waiting = asyncio.ensure_future((await bounded("the handle", starting)).result())
        invocation.end(0)
        await reattached(wired, node)
        await wired.clock.until_asleep(waits.REATTACH_DEADLINE)
        wired.clock.advance(4.5)
        assert wired.clock.asleep(waits.REATTACH_DEADLINE) == 1
        wired.clock.advance(0.5)
        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", waiting)
        assert raised.value.code is OutcomeCode.DEADLINE_EXCEEDED


@pytest.mark.parametrize(
    ("failed", "again"),
    [
        (RpcFailed(no_node_answered=True), True),
        (RpcFailed(refusal=(RpcCode.UNAVAILABLE, "draining")), True),
        (RpcFailed(refusal=(RpcCode.NOT_FOUND, "gone")), False),
        (RpcFailed(token_error=g.empty_assertion()), False),
        (RpcFailed(violation=ProtocolViolation(Violation.STATUS_STATE_UNREADABLE)), False),
    ],
)
def test_only_a_re_attach_a_later_try_may_pass_is_tried_again(
    failed: RpcFailed,
    again: bool,  # noqa: FBT001
) -> None:
    assert isinstance(retry_of(failed), _Again) is again


@async_test
async def test_a_handle_whose_call_ended_for_good_has_nothing_left_to_detach() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        starting, invocation, node = await started(wired)
        handle = await bounded("the handle", starting)
        waiting = asyncio.ensure_future(handle.completion())
        invocation.end(0)
        (await reattached(wired, node)).end(RpcCode.NOT_FOUND.value, "gone")
        await bounded("the end", waiting)
        await bounded("the detach", handle.detach())
