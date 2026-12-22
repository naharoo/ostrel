from __future__ import annotations

import asyncio
from pathlib import Path

import pytest

import ostrel
from ostrel import waits
from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.gateway_rpcs import RpcFailed
from ostrel.outcome import RpcCode
from ostrel.responder import frames
from ostrel.token import AssertionEmptyError
from support.aio import async_test, bounded
from support.peer import ScriptedPeer
from support.session_node import SESSION_PATH, SessionNode
from support.wired import Wired

BOUND = 2.0


async def accepted(wired: Wired) -> SessionNode:
    return await SessionNode.accept(await bounded("a connection", wired.peer.connection()))


@async_test
async def test_a_session_opens_with_the_hello_the_token_and_what_the_sdk_can_do() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        opening = asyncio.ensure_future(wired.gateway.session(frames.hello(None), BOUND))
        node = await accepted(wired)
        assert node.headers[":path"] == SESSION_PATH
        assert node.headers["authorization"] == "Bearer tok-1"
        assert node.headers["ostrel-sdk"] == f"ostrel-python/{ostrel.SDK_VERSION}"
        assert node.headers["ostrel-capabilities"] == "drain_ack,progress,resume,streams"
        assert node.hello == frames.hello(None)
        node.stream.respond()
        opened = await bounded("the session", opening)
        assert opened.generation is not None
        node.send(pb.SessionServerFrame(drained=pb.Drained()))
        assert (
            await bounded("a frame", opened.stream.read())
            == pb.SessionServerFrame(drained=pb.Drained()).SerializeToString()
        )


@async_test
async def test_a_token_the_node_refuses_is_renewed_once_and_the_session_opened_again() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        opening = asyncio.ensure_future(wired.gateway.session(frames.hello(None), BOUND))
        connection = await bounded("a connection", peer.connection())
        first = await SessionNode.accept(connection)
        assert first.headers["authorization"] == "Bearer tok-1"
        first.end(RpcCode.UNAUTHENTICATED.value, "expired")
        second = await SessionNode.accept(connection)
        assert second.headers["authorization"] == "Bearer tok-2"
        second.stream.respond()
        await bounded("the session", opening)
        assert len(wired.issued.asked) == 2


@async_test
async def test_a_token_refused_twice_is_a_refusal_and_is_not_asked_for_again() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        opening = asyncio.ensure_future(wired.gateway.session(frames.hello(None), BOUND))
        connection = await bounded("a connection", peer.connection())
        (await SessionNode.accept(connection)).end(RpcCode.UNAUTHENTICATED.value, "expired")
        (await SessionNode.accept(connection)).end(RpcCode.UNAUTHENTICATED.value, "still no")
        with pytest.raises(RpcFailed) as refused:
            await bounded("the refusal", opening)
        assert refused.value.refusal == (RpcCode.UNAUTHENTICATED, "still no")
        assert len(wired.issued.asked) == 2


@async_test
async def test_a_session_the_node_refuses_for_another_reason_is_that_refusal() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        opening = asyncio.ensure_future(wired.gateway.session(frames.hello(None), BOUND))
        (await accepted(wired)).end(RpcCode.PERMISSION_DENIED.value, "no")
        with pytest.raises(RpcFailed) as refused:
            await bounded("the refusal", opening)
        assert refused.value.refusal == (RpcCode.PERMISSION_DENIED, "no")


@async_test
async def test_a_node_that_does_not_answer_within_the_bound_loses_its_connection() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        opening = asyncio.ensure_future(wired.gateway.session(frames.hello(None), BOUND))
        node = await accepted(wired)
        await wired.clock.until_asleep(waits.SESSION_OPEN)
        wired.clock.advance(BOUND - 0.5)
        assert wired.clock.asleep(waits.SESSION_OPEN) == 1
        wired.clock.advance(0.5)
        with pytest.raises(RpcFailed) as silent:
            await bounded("the end of the attempt", opening)
        assert silent.value.no_node_answered
        await bounded("the connection to close", node.stream._connection.until_closed())


@async_test
async def test_a_client_with_no_token_opens_no_session() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        wired.issued.failure = AssertionEmptyError(Path("/a"))
        with pytest.raises(RpcFailed) as refused:
            await bounded("the failure", wired.gateway.session(frames.hello(None), BOUND))
        assert refused.value.token_error is not None
        assert wired.dials == 0


@async_test
async def test_a_connection_that_cannot_be_made_is_a_refusal_that_is_not_silence() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        wired.fail_dials.append(ConnectionRefusedError("refused"))
        with pytest.raises(RpcFailed) as refused:
            await bounded("the failure", wired.gateway.session(frames.hello(None), BOUND))
        assert refused.value.refusal is not None
        assert refused.value.refusal[0] is RpcCode.UNAVAILABLE


@async_test
async def test_the_token_the_client_holds_is_read_and_renewed_through_the_gateway() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        assert (await wired.gateway.current_token()).expose() == "tok-1"
        assert (await wired.gateway.current_token()).expose() == "tok-1"
        wired.gateway.renew_token()
        assert (await wired.gateway.current_token()).expose() == "tok-2"
