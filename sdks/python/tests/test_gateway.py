"""The rpcs of the gateway: authenticated, bounded, and sent again only when never written."""

from __future__ import annotations

import asyncio
from pathlib import Path

import h2.errors
import pytest
from ostrel.backoff import ReconnectBackoff
from ostrel.gateway_rpcs import Following, Gateway, RpcFailed

from ostrel import waits
from ostrel.bounds import Bounds
from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.outcome import RpcCode
from ostrel.pool import Pool
from ostrel.timing import Time
from ostrel.token import AssertionEmptyError, TokenError
from ostrel.transport import Target
from support.aio import async_test, bounded
from support.gateway import CALL, GatewayNode
from support.manual_time import ManualTime
from support.peer import ScriptedPeer
from support.tokens import IssuedTokens

INVOKE = "/ostrel.gateway.v1.Gateway/Invoke"
HEADER = pb.CallHeader(op="acme.orders.v1.Orders/Create", payload=b"p")


class Wired:
    """A gateway client over a scripted peer, with the clock and the tokens a test moves."""

    def __init__(self, peer: ScriptedPeer, *, bounds: Bounds | None = None) -> None:
        self.peer = peer
        self.clock = ManualTime()
        self.time = Time(self.clock)
        self.issued = IssuedTokens()
        self.dials = 0
        self.started = asyncio.Event()
        self.fail_dials: list[OSError] = []
        self.hold_dial: asyncio.Event | None = None
        target = Target(peer.listening.host, peer.listening.port)
        self.pool = Pool(target, time=self.time, opener=self._open)
        self.gateway = Gateway(
            self.pool,
            self.issued.tokens(self.time),
            self.time,
            bounds or Bounds(),
            ReconnectBackoff(lambda window: window),
        )

    async def _open(self, target: Target) -> tuple[asyncio.StreamReader, asyncio.StreamWriter]:
        self.dials += 1
        self.started.set()
        if self.hold_dial is not None:
            await self.hold_dial.wait()
        if self.fail_dials:
            raise self.fail_dials.pop(0)
        return await asyncio.open_connection(target.host, target.port)

    async def node(self) -> GatewayNode:
        return GatewayNode(await bounded("a connection", self.peer.connection()))


@async_test
async def test_an_invoke_says_who_calls_and_what_it_can_read_and_opens_with_the_header() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        invoking = asyncio.ensure_future(wired.gateway.invoke(HEADER, Following.RESULT))
        invocation = await (await wired.node()).invoke()
        assert invocation.header == HEADER
        assert invocation.metadata[":path"] == INVOKE
        assert invocation.metadata["authorization"] == "Bearer tok-1"
        assert invocation.metadata["ostrel-sdk"] == "ostrel-python/0.1.0"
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
        assert raised.value.refusal is not None
        assert raised.value.refusal[0] is RpcCode.UNAVAILABLE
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
        assert raised.value.refusal is not None
        code, message = raised.value.refusal
        assert (code, "two" in message) == (RpcCode.UNAVAILABLE, True)
        assert wired.dials == 2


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
