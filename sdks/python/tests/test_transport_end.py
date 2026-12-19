from __future__ import annotations

import asyncio

from ostrel.timing import Time
from ostrel.transport import Connection, Target
from support.aio import async_test, bounded
from support.manual_time import ManualTime
from support.peer import ScriptedPeer
from support.session_node import until_half_closed


@async_test
async def test_ending_a_call_writes_no_more_messages_and_ends_the_request_side() -> None:
    async with ScriptedPeer.listen() as peer:
        target = Target(peer.listening.host, peer.listening.port)
        connection = await Connection.open(target, time=Time(ManualTime()))
        stream = await connection.open_stream("/x/Y")
        await stream.write(b"first")
        node = await bounded("a connection", peer.connection())
        request = await node.request()
        assert await request.message() == b"first"
        ending = asyncio.ensure_future(stream.end())
        await bounded("the end", ending)
        await until_half_closed(request)
        request.respond()
        request.finish(0)
        assert await bounded("the end", stream.read()) is None
        await stream.end()
        await connection.aclose()
