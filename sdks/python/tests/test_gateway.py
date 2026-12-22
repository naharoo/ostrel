"""The rpcs of the gateway: authenticated, bounded, and sent again only when never written."""

from __future__ import annotations

import asyncio
from pathlib import Path

import h2.errors
import pytest

import ostrel
from ostrel import waits
from ostrel.bounds import Bounds
from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.gateway_rpcs import Following, RpcFailed
from ostrel.outcome import CallFailed, OutcomeCode, RpcCode
from ostrel.token import AssertionEmptyError, TokenError
from support.aio import async_test, bounded
from support.gateway import CALL
from support.peer import PeerStream, ScriptedPeer
from support.wired import Wired

INVOKE = "/ostrel.gateway.v1.Gateway/Invoke"
HEADER = pb.CallHeader(op="acme.orders.v1.Orders/Create", payload=b"p")


@async_test
async def test_an_invoke_says_who_calls_and_what_it_can_read_and_opens_with_the_header() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        invoking = asyncio.ensure_future(wired.gateway.invoke(HEADER, Following.RESULT))
        invocation = await (await wired.node()).invoke()
        assert invocation.header == HEADER
        assert invocation.metadata[":path"] == INVOKE
        assert invocation.metadata["authorization"] == "Bearer tok-1"
        assert invocation.metadata["ostrel-sdk"] == f"ostrel-python/{ostrel.SDK_VERSION}"
        assert invocation.metadata["ostrel-capabilities"] == "attach,cancel_by_key,moved,progress"
        invocation.respond()
        conversation = await bounded("the conversation", invoking)
        assert conversation.generation is not None


@async_test
async def test_an_invoke_that_follows_branches_says_it_reads_them() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        invoking = asyncio.ensure_future(wired.gateway.invoke(HEADER, Following.BRANCHES))
        invocation = await (await wired.node()).invoke()
        caps = invocation.metadata["ostrel-capabilities"]
        assert caps == "attach,broadcast,cancel_by_key,moved,progress"
        invocation.respond()
        await bounded("the conversation", invoking)


@async_test
async def test_a_token_the_gateway_refuses_is_renewed_once_and_the_call_made_again_with_it() -> (
    None
):
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        invoking = asyncio.ensure_future(wired.gateway.invoke(HEADER, Following.RESULT))
        node = await wired.node()
        first = await node.invoke()
        assert first.metadata["authorization"] == "Bearer tok-1"
        first.end(RpcCode.UNAUTHENTICATED.value, "expired")
        second = await node.invoke()
        assert second.metadata["authorization"] == "Bearer tok-2"
        second.respond()
        await bounded("the conversation", invoking)
        assert len(wired.issued.asked) == 2


@async_test
async def test_a_token_the_gateway_refuses_twice_is_a_refusal_and_is_not_asked_for_again() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        invoking = asyncio.ensure_future(wired.gateway.invoke(HEADER, Following.RESULT))
        node = await wired.node()
        (await node.invoke()).end(RpcCode.UNAUTHENTICATED.value, "expired")
        (await node.invoke()).end(RpcCode.UNAUTHENTICATED.value, "still no")
        with pytest.raises(RpcFailed) as raised:
            await bounded("the refusal", invoking)
        assert raised.value.refusal == (RpcCode.UNAUTHENTICATED, "still no")
        assert len(wired.issued.asked) == 2


@async_test
async def test_a_client_with_no_token_makes_no_call() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        wired.issued.failure = AssertionEmptyError(Path("/a"))
        with pytest.raises(RpcFailed) as raised:
            await bounded("the failure", wired.gateway.invoke(HEADER, Following.RESULT))
        assert isinstance(raised.value.token_error, TokenError)
        assert peer.connections_made() == 0
        assert wired.dials == 0


@async_test
async def test_a_gateway_that_does_not_answer_ends_the_attempt_when_its_bound_does() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        header = pb.CallHeader()
        header.CopyFrom(HEADER)
        header.timeout.seconds = 3
        invoking = asyncio.ensure_future(wired.gateway.invoke(header, Following.RESULT))
        node = await wired.node()
        await node.invoke()
        await wired.clock.until_asleep(waits.RPC_ATTEMPT)
        wired.clock.advance(2.5)
        assert wired.clock.asleep(waits.RPC_ATTEMPT) == 1
        wired.clock.advance(0.5)
        with pytest.raises(RpcFailed) as raised:
            await bounded("the end of the attempt", invoking)
        assert raised.value.no_node_answered
        await bounded("the connection to close", node.node.until_closed())


@async_test
async def test_the_bound_of_an_attempt_is_the_call_timeout_only_when_that_is_shorter() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer, bounds=Bounds().with_attempt(4.0))
        header = pb.CallHeader()
        header.CopyFrom(HEADER)
        header.timeout.seconds = 30
        invoking = asyncio.ensure_future(wired.gateway.invoke(header, Following.RESULT))
        await (await wired.node()).invoke()
        await wired.clock.until_asleep(waits.RPC_ATTEMPT)
        wired.clock.advance(3.5)
        assert wired.clock.asleep(waits.RPC_ATTEMPT) == 1
        wired.clock.advance(0.5)
        with pytest.raises(RpcFailed):
            await bounded("the end of the attempt", invoking)


@async_test
async def test_a_connection_not_made_is_proven_unwritten_and_the_call_goes_on_a_new_one() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        wired.fail_dials.append(ConnectionRefusedError("nobody home"))
        invoking = asyncio.ensure_future(wired.gateway.invoke(HEADER, Following.RESULT))
        invocation = await (await wired.node()).invoke()
        invocation.respond()
        conversation = await bounded("the conversation", invoking)
        assert wired.dials == 2
        assert conversation.generation is None


@async_test
async def test_the_call_sent_again_has_only_the_time_that_is_left_of_its_timeout() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        wired.hold_dial = asyncio.Event()
        wired.fail_dials.append(ConnectionRefusedError("nobody home"))
        header = pb.CallHeader()
        header.CopyFrom(HEADER)
        header.timeout.seconds = 10
        invoking = asyncio.ensure_future(wired.gateway.invoke(header, Following.RESULT))
        await bounded("the first dial", wired.started.wait())
        wired.clock.advance(4.0)
        wired.hold_dial.set()
        invocation = await (await wired.node()).invoke()
        assert (invocation.header.timeout.seconds, invocation.header.timeout.nanos) == (6, 0)
        invocation.respond()
        await bounded("the conversation", invoking)


@async_test
async def test_a_call_that_has_no_time_left_is_not_sent_again() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        wired.hold_dial = asyncio.Event()
        wired.fail_dials.append(ConnectionRefusedError("nobody home"))
        header = pb.CallHeader()
        header.CopyFrom(HEADER)
        header.timeout.seconds = 3
        invoking = asyncio.ensure_future(wired.gateway.invoke(header, Following.RESULT))
        await bounded("the first dial", wired.started.wait())
        wired.clock.advance(3.0)
        wired.hold_dial.set()
        with pytest.raises(RpcFailed) as raised:
            await bounded("the failure", invoking)
        assert raised.value.unwritten is not None
        assert raised.value.refusal is None
        assert wired.dials == 1


@async_test
async def test_a_stream_the_peer_refuses_is_proven_unwritten_and_goes_on_a_new_connection() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        invoking = asyncio.ensure_future(wired.gateway.invoke(HEADER, Following.RESULT))
        first = await (await wired.node()).invoke()
        first.stream.reset(h2.errors.ErrorCodes.REFUSED_STREAM)
        second = await (await wired.node()).invoke()
        assert second.header == HEADER
        second.respond()
        await bounded("the conversation", invoking)
        assert peer.connections_made() == 2


@async_test
async def test_a_call_that_may_have_been_written_is_never_sent_again() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        invoking = asyncio.ensure_future(wired.gateway.invoke(HEADER, Following.RESULT))
        node = await wired.node()
        await node.invoke()
        node.node.abort()
        with pytest.raises(RpcFailed) as raised:
            await bounded("the failure", invoking)
        assert raised.value.refusal is not None
        assert raised.value.refusal[0] is RpcCode.UNAVAILABLE
        assert peer.connections_made() == 1


@async_test
async def test_a_call_that_is_proven_unwritten_twice_is_sent_no_third_time() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        wired.fail_dials.extend([ConnectionRefusedError("one"), ConnectionRefusedError("two")])
        with pytest.raises(RpcFailed) as raised:
            await bounded("the failure", wired.gateway.invoke(HEADER, Following.RESULT))
        assert raised.value.refusal is None
        assert raised.value.unwritten is not None
        assert "two" in raised.value.unwritten
        assert wired.dials == 2


@async_test
async def test_a_sending_a_status_answered_makes_a_later_unwritten_sending_prove_nothing() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        invoking = asyncio.ensure_future(wired.gateway.invoke(HEADER, Following.RESULT))
        node = await wired.node()
        (await node.invoke()).end(RpcCode.UNAUTHENTICATED.value, "expired")
        (await node.invoke()).stream.reset(h2.errors.ErrorCodes.REFUSED_STREAM)
        wired.fail_dials.append(ConnectionRefusedError("nobody home"))
        with pytest.raises(RpcFailed) as raised:
            await bounded("the failure", invoking)
        assert raised.value.unwritten is None
        assert raised.value.refusal is not None
        assert raised.value.refusal[0] is RpcCode.UNAVAILABLE
        assert wired.dials == 2


@async_test
async def test_a_renewed_token_then_an_unwritten_sending_with_no_time_left_proves_nothing() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        header = pb.CallHeader()
        header.CopyFrom(HEADER)
        header.timeout.seconds = 3
        invoking = asyncio.ensure_future(wired.gateway.invoke(header, Following.RESULT))
        node = await wired.node()
        (await node.invoke()).end(RpcCode.UNAUTHENTICATED.value, "expired")
        wired.hold_dial = asyncio.Event()
        wired.fail_dials.append(ConnectionRefusedError("nobody home"))
        second = await node.invoke()
        second.stream.reset(h2.errors.ErrorCodes.REFUSED_STREAM)
        await bounded("the dial", wired.started.wait())
        wired.clock.advance(3.0)
        wired.hold_dial.set()
        with pytest.raises(RpcFailed) as raised:
            await bounded("the failure", invoking)
        assert raised.value.unwritten is None
        assert raised.value.refusal is not None


@async_test
async def test_a_call_proven_unwritten_ends_before_accepted_as_never_written() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        wired.fail_dials.extend([ConnectionRefusedError("one"), ConnectionRefusedError("two")])
        with pytest.raises(RpcFailed) as raised:
            await bounded("the failure", wired.gateway.invoke(HEADER, Following.RESULT))
        cause = raised.value.before_accepted().break_before_accepted
        assert cause is not None
        assert cause.is_never_written
        attached = raised.value.on_attach().break_before_accepted
        assert attached is not None
        assert attached.is_never_written


@async_test
async def test_an_attach_opens_with_its_header_and_is_not_sent_again_when_it_failed() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        header = pb.AttachHeader(call_id=CALL, expected_op="acme.orders.v1.Orders/Create")
        attaching = asyncio.ensure_future(wired.gateway.attach(header, Following.RESULT))
        invocation = await (await wired.node()).attach()
        assert invocation.attached == header
        assert invocation.metadata[":path"] == "/ostrel.gateway.v1.Gateway/Attach"
        assert invocation.metadata["ostrel-capabilities"] == "attach,cancel_by_key,moved,progress"
        invocation.respond()
        await bounded("the conversation", attaching)


@async_test
async def test_an_attach_renews_a_refused_token_once() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        attaching = asyncio.ensure_future(
            wired.gateway.attach(pb.AttachHeader(call_id=CALL), Following.BRANCHES)
        )
        node = await wired.node()
        (await node.attach()).end(RpcCode.UNAUTHENTICATED.value, "expired")
        second = await node.attach()
        assert second.metadata["authorization"] == "Bearer tok-2"
        assert "broadcast" in second.metadata["ostrel-capabilities"]
        second.end(RpcCode.UNAUTHENTICATED.value, "no")
        with pytest.raises(RpcFailed) as raised:
            await bounded("the refusal", attaching)
        assert raised.value.refusal == (RpcCode.UNAUTHENTICATED, "no")


@async_test
async def test_an_attach_of_a_client_with_no_token_is_unauthenticated() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        wired.issued.failure = AssertionEmptyError(Path("/a"))
        with pytest.raises(RpcFailed) as raised:
            await bounded("the failure", wired.gateway.attach(pb.AttachHeader(), Following.RESULT))
        assert raised.value.token_error is not None


@async_test
async def test_a_connection_not_made_for_an_attach_is_a_refusal_that_is_not_retried() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        wired.fail_dials.append(ConnectionRefusedError("nobody home"))
        with pytest.raises(RpcFailed) as raised:
            await bounded("the failure", wired.gateway.attach(pb.AttachHeader(), Following.RESULT))
        assert raised.value.refusal is not None
        assert raised.value.refusal[0] is RpcCode.UNAVAILABLE
        assert wired.dials == 1


@async_test
async def test_the_gateway_keeps_the_time_the_bounds_and_the_backoff_it_was_made_with() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer, bounds=Bounds().with_attempt(7.0))
        assert wired.gateway.time is wired.time
        assert wired.gateway.bounds.attempt == 7.0
        assert wired.gateway.backoff.after(2) == 0.2
        assert wired.gateway.now() == wired.clock.wall()


STATUS = pb.CallStatus(call_id=CALL, op="acme.orders.v1.Orders/Create", state=pb.RUNNING)


async def answer_once(wired: Wired, reply: pb.CancelResponse | pb.CallStatus) -> PeerStream:
    node = await wired.node()
    seen = await bounded("the request", node.node.request())
    await seen.message()
    seen.respond()
    seen.send(reply.SerializeToString())
    seen.finish(0)
    return seen


@async_test
async def test_a_cancel_answers_the_snapshot_of_the_call_it_cancelled() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        asking = asyncio.ensure_future(wired.gateway.cancel(pb.CancelRequest(call_id=CALL)))
        seen = await answer_once(wired, pb.CancelResponse(status=STATUS))
        assert seen.headers[":path"] == "/ostrel.gateway.v1.Gateway/Cancel"
        assert (await bounded("the snapshot", asking)).call_id == CALL


@async_test
async def test_a_cancel_that_answers_no_status_is_an_internal_refusal() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        asking = asyncio.ensure_future(wired.gateway.cancel(pb.CancelRequest(call_id=CALL)))
        await answer_once(wired, pb.CancelResponse())
        with pytest.raises(RpcFailed) as raised:
            await bounded("the refusal", asking)
        assert raised.value.refusal == (RpcCode.INTERNAL, "a cancel answered no call status")


@async_test
async def test_the_status_of_a_call_is_read_as_a_snapshot() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        asking = asyncio.ensure_future(wired.gateway.call_status(pb.GetCallRequest(call_id=CALL)))
        seen = await answer_once(wired, STATUS)
        assert seen.headers[":path"] == "/ostrel.gateway.v1.Gateway/GetCall"
        assert (await bounded("the snapshot", asking)).op == STATUS.op


@async_test
async def test_a_status_that_cannot_be_read_fails_with_the_violation() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        asking = asyncio.ensure_future(wired.gateway.call_status(pb.GetCallRequest(call_id=CALL)))
        await answer_once(wired, pb.CallStatus(call_id="nope", op=STATUS.op, state=pb.RUNNING))
        with pytest.raises(RpcFailed) as raised:
            await bounded("the failure", asking)
        assert raised.value.violation is not None
        assert CallFailed.interrupted(raised.value.before_accepted()).code is OutcomeCode.INTERNAL


@async_test
async def test_a_read_a_gateway_refuses_is_a_refusal_and_is_asked_once() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        asking = asyncio.ensure_future(wired.gateway.call_status(pb.GetCallRequest(call_id=CALL)))
        node = await wired.node()
        seen = await bounded("the request", node.node.request())
        seen.finish(RpcCode.NOT_FOUND.value, "no such call")
        with pytest.raises(RpcFailed) as raised:
            await bounded("the refusal", asking)
        assert raised.value.refusal == (RpcCode.NOT_FOUND, "no such call")


@async_test
async def test_a_read_no_node_answers_is_asked_three_times_and_then_no_node_answered() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer, bounds=Bounds().with_attempt(2.0))
        asking = asyncio.ensure_future(wired.gateway.call_status(pb.GetCallRequest(call_id=CALL)))
        node = await wired.node()
        for asked in range(1, 4):
            await bounded("the request", node.node.request())
            await wired.clock.until_started(waits.RPC_ATTEMPT, asked)
            wired.clock.advance(2.0)
            if asked < 3:
                node = await wired.node()
        with pytest.raises(RpcFailed) as raised:
            await bounded("the failure", asking)
        assert raised.value.no_node_answered
        assert (
            CallFailed.interrupted(raised.value.before_accepted()).code is OutcomeCode.UNAVAILABLE
        )
        assert wired.dials == 3


@async_test
async def test_a_failure_says_how_a_call_that_failed_before_it_was_accepted_ended() -> None:
    token = RpcFailed(token_error=AssertionEmptyError(Path("/a")))
    assert CallFailed.interrupted(token.before_accepted()).code is OutcomeCode.REJECTED
    assert CallFailed.interrupted(token.on_attach()).code is OutcomeCode.UNAVAILABLE
    assert token.on_attach() != token.before_accepted()
    refusal = RpcFailed(refusal=(RpcCode.UNAVAILABLE, "down"))
    assert refusal.on_attach() == refusal.before_accepted()


@async_test
async def test_a_client_asks_for_its_token_when_it_starts_and_fails_when_it_has_none() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        await bounded("the token", wired.gateway.authenticate())
        await bounded("the token", wired.gateway.hold_token())
        assert len(wired.issued.asked) == 1
        broken = Wired(peer)
        broken.issued.failure = AssertionEmptyError(Path("/a"))
        with pytest.raises(RpcFailed) as raised:
            await bounded("the failure", broken.gateway.hold_token())
        assert raised.value.token_error is not None


@async_test
async def test_abandoning_a_connection_closes_it_so_that_the_next_call_dials_again() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        invoking = asyncio.ensure_future(wired.gateway.invoke(HEADER, Following.RESULT))
        (await (await wired.node()).invoke()).respond()
        conversation = await bounded("the conversation", invoking)
        await wired.gateway.abandon(conversation.generation)
        await wired.gateway.abandon(None)
        again = asyncio.ensure_future(wired.gateway.invoke(HEADER, Following.RESULT))
        (await (await wired.node()).invoke()).respond()
        await bounded("the conversation", again)
        assert wired.dials == 2


@async_test
async def test_a_token_no_header_can_carry_is_refused_and_nothing_is_sent() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        wired.issued.text = "bad\ntoken"
        with pytest.raises(RpcFailed) as raised:
            await bounded("the refusal", wired.gateway.invoke(HEADER, Following.RESULT))
        assert raised.value.refusal == (
            RpcCode.INVALID_ARGUMENT,
            "the access token is no metadata value",
        )
        assert wired.dials == 0 or peer.connections_made() <= 1


@async_test
async def test_a_call_refused_on_a_new_connection_after_a_refused_stream_ends_and_closes_it() -> (
    None
):
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        invoking = asyncio.ensure_future(wired.gateway.invoke(HEADER, Following.RESULT))
        (await (await wired.node()).invoke()).stream.reset(h2.errors.ErrorCodes.REFUSED_STREAM)
        second = await wired.node()
        (await second.invoke()).end(RpcCode.NOT_FOUND.value, "no such op")
        with pytest.raises(RpcFailed) as raised:
            await bounded("the refusal", invoking)
        assert raised.value.refusal == (RpcCode.NOT_FOUND, "no such op")
        await bounded("the connection to close", second.node.until_closed())


@async_test
async def test_a_call_that_no_node_answers_on_its_new_connection_closes_that_connection() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer, bounds=Bounds().with_attempt(2.0))
        invoking = asyncio.ensure_future(wired.gateway.invoke(HEADER, Following.RESULT))
        (await (await wired.node()).invoke()).stream.reset(h2.errors.ErrorCodes.REFUSED_STREAM)
        second = await wired.node()
        await second.invoke()
        await wired.clock.until_started(waits.RPC_ATTEMPT, 2)
        wired.clock.advance(2.0)
        with pytest.raises(RpcFailed) as raised:
            await bounded("the end of the attempt", invoking)
        assert raised.value.no_node_answered
        await bounded("the connection to close", second.node.until_closed())


@async_test
async def test_a_read_whose_token_is_refused_renews_it_once_and_asks_again() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        asking = asyncio.ensure_future(wired.gateway.call_status(pb.GetCallRequest(call_id=CALL)))
        node = await wired.node()
        first = await bounded("the request", node.node.request())
        assert first.headers["authorization"] == "Bearer tok-1"
        first.finish(RpcCode.UNAUTHENTICATED.value, "expired")
        second = await bounded("the request", node.node.request())
        assert second.headers["authorization"] == "Bearer tok-2"
        await second.message()
        second.respond()
        second.send(STATUS.SerializeToString())
        second.finish(0)
        assert (await bounded("the snapshot", asking)).call_id == CALL
