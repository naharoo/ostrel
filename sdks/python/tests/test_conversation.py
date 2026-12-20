"""The stream of one call as a caller reads it: its frames, its silence, and how it ends."""

from __future__ import annotations

import asyncio
from typing import TYPE_CHECKING

import h2.errors
import pytest

from ostrel import waits
from ostrel.conversation import (
    Accepted,
    Branch,
    Completed,
    Conversation,
    Decided,
    Progress,
    StreamBroke,
)
from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.outcome import ProtocolBroken, Response, RpcCode, StreamBreak, Violation
from ostrel.rpc import open_call
from ostrel.timing import Time
from ostrel.transport import Connection, Target
from support import gateway as g
from support.aio import async_test, bounded
from support.manual_time import ManualTime
from support.peer import ScriptedPeer

if TYPE_CHECKING:
    from support.peer import PeerStream

PATH = "/ostrel.gateway.v1.Gateway/Invoke"
FIRST = pb.InvokeClientFrame(header=pb.CallHeader(op="o"))


class Opened:
    """A conversation, the stream of the node it speaks to, and the clock it is bounded by."""

    def __init__(
        self,
        conversation: Conversation,
        seen: PeerStream,
        clock: ManualTime,
        connection: Connection,
    ) -> None:
        self.conversation = conversation
        self.seen = seen
        self.clock = clock
        self.connection = connection

    def send(self, frame: pb.InvokeServerFrame) -> None:
        self.seen.send(frame.SerializeToString())


async def opened(peer: ScriptedPeer, *, owned: bool = False) -> Opened:
    clock = ManualTime()
    time = Time(clock)
    connection = await bounded(
        "the connection",
        Connection.open(Target(peer.listening.host, peer.listening.port), time=time),
    )
    node = await peer.connection()
    starting = asyncio.ensure_future(open_call(connection, PATH, FIRST, {}))
    seen = await node.request()
    await seen.message()
    seen.respond()
    stream = await bounded("the call", starting)
    conversation = Conversation.of_invoke(
        stream, time, generation=3, owned=connection if owned else None
    )
    return Opened(conversation, seen, clock, connection)


@async_test
async def test_an_accepted_call_says_which_call_it_is_until_when_and_whether_it_joined_one() -> (
    None
):
    async with ScriptedPeer.listen() as peer:
        node = await opened(peer)
        node.send(g.accepted(deadline=g.DEADLINE + 0.25, attached=True, deprecated=True))
        read = await bounded("the frame", node.conversation.read())
        assert isinstance(read, Accepted)
        call = read.call
        assert (call.call_id, call.deadline, call.attached, call.deprecated) == (
            g.CALL,
            g.DEADLINE + 0.25,
            True,
            True,
        )
        assert call.keepalive_interval == 30.0
        assert node.conversation.generation == 3
        assert node.conversation.keepalive_interval == 30.0


@pytest.mark.parametrize(
    ("named", "used"),
    [(10.0, 10.0), (0.5, 1.0), (7200.0, 3600.0), (1.0, 1.0), (3600.0, 3600.0), (None, 30.0)],
)
@async_test
async def test_the_keepalive_interval_a_node_names_is_kept_within_one_second_and_one_hour(
    named: float | None, used: float
) -> None:
    async with ScriptedPeer.listen() as peer:
        node = await opened(peer)
        node.send(g.accepted(keepalive=named))
        read = await bounded("the frame", node.conversation.read())
        assert isinstance(read, Accepted)
        assert read.call.keepalive_interval == used
        assert node.conversation.keepalive_interval == used


@async_test
async def test_a_node_that_names_no_interval_at_all_gets_the_default_one() -> None:
    async with ScriptedPeer.listen() as peer:
        node = await opened(peer)
        frame = g.accepted()
        frame.accepted.keepalive_interval.seconds = 0
        node.send(frame)
        read = await bounded("the frame", node.conversation.read())
        assert isinstance(read, Accepted)
        assert read.call.keepalive_interval == 30.0


@pytest.mark.parametrize(
    ("frame", "violation", "subject"),
    [
        (g.accepted("nope"), Violation.ACCEPTED_NOT_A_CALL_ID, "nope"),
        (g.accepted(deadline=None), Violation.ACCEPTED_WITHOUT_DEADLINE, ""),
    ],
)
@async_test
async def test_an_accepted_frame_that_cannot_be_read_is_a_broken_protocol(
    frame: pb.InvokeServerFrame, violation: Violation, subject: str
) -> None:
    async with ScriptedPeer.listen() as peer:
        node = await opened(peer)
        node.send(frame)
        with pytest.raises(ProtocolBroken) as raised:
            await bounded("the frame", node.conversation.read())
        assert (raised.value.violation.kind, raised.value.violation.subject) == (violation, subject)


@async_test
async def test_an_accepted_frame_whose_deadline_is_no_point_in_time_is_a_broken_protocol() -> None:
    async with ScriptedPeer.listen() as peer:
        node = await opened(peer)
        frame = g.accepted()
        frame.accepted.deadline.nanos = -1
        node.send(frame)
        with pytest.raises(ProtocolBroken) as raised:
            await bounded("the frame", node.conversation.read())
        assert raised.value.violation.kind is Violation.ACCEPTED_DEADLINE_NOT_A_TIME


@async_test
async def test_keepalives_are_never_read_as_frames_and_progress_is() -> None:
    async with ScriptedPeer.listen() as peer:
        node = await opened(peer)
        node.send(g.keepalive())
        node.send(g.keepalive())
        frame = g.progress(40, "halfway")
        frame.progress.at.seconds = 1_700_000_001
        node.send(frame)
        read = await bounded("the frame", node.conversation.read())
        assert read == Progress(percent=40, message="halfway", at=1_700_000_001.0)
        node.send(g.progress(None))
        assert await bounded("the frame", node.conversation.read()) == Progress(None, "", None)


@async_test
async def test_progress_of_more_than_a_hundred_percent_is_a_broken_protocol() -> None:
    async with ScriptedPeer.listen() as peer:
        node = await opened(peer)
        node.send(g.progress(101))
        with pytest.raises(ProtocolBroken) as raised:
            await bounded("the frame", node.conversation.read())
        assert raised.value.violation.kind is Violation.PROGRESS_OUT_OF_RANGE
        assert raised.value.violation.subject == "101"


@async_test
async def test_a_final_frame_completes_the_call_and_one_with_branches_decides_it() -> None:
    async with ScriptedPeer.listen() as peer:
        node = await opened(peer)
        node.send(g.final(payload=b"done"))
        assert await bounded("the frame", node.conversation.read()) == Completed(Response(b"done"))
        node.send(g.final(payload=b"", branches=[g.branch("eu")]))
        read = await bounded("the frame", node.conversation.read())
        assert isinstance(read, Decided)
        assert read.completion == Response(b"")
        assert [b.group for b in read.branches] == ["eu"]


@async_test
async def test_a_branch_frame_is_read_as_the_branch_it_carries() -> None:
    async with ScriptedPeer.listen() as peer:
        node = await opened(peer)
        node.send(g.branch_frame("eu", payload=b"x"))
        read = await bounded("the frame", node.conversation.read())
        assert isinstance(read, Branch)
        assert (read.frame.group, read.frame.payload) == ("eu", b"x")


@async_test
async def test_a_call_a_node_moved_is_a_stream_that_broke() -> None:
    async with ScriptedPeer.listen() as peer:
        node = await opened(peer)
        node.send(g.moved("draining"))
        with pytest.raises(StreamBroke) as raised:
            await bounded("the frame", node.conversation.read())
        assert raised.value.broken == StreamBreak.moved("draining")


@pytest.mark.parametrize(
    ("frame", "violation", "subject"),
    [
        (pb.InvokeServerFrame(), Violation.EMPTY_FRAME, ""),
        (g.item(), Violation.UNEXPECTED_FRAME, "an item"),
        (g.credit_frame(), Violation.UNEXPECTED_FRAME, "credits"),
    ],
)
@async_test
async def test_a_frame_a_call_of_this_kind_is_never_sent_is_a_broken_protocol(
    frame: pb.InvokeServerFrame, violation: Violation, subject: str
) -> None:
    async with ScriptedPeer.listen() as peer:
        node = await opened(peer)
        node.send(frame)
        with pytest.raises(ProtocolBroken) as raised:
            await bounded("the frame", node.conversation.read())
        assert (raised.value.violation.kind, raised.value.violation.subject) == (violation, subject)


@async_test
async def test_a_stream_the_gateway_closes_with_no_final_frame_is_closed() -> None:
    async with ScriptedPeer.listen() as peer:
        node = await opened(peer)
        node.seen.finish(0)
        with pytest.raises(StreamBroke) as raised:
            await bounded("the end", node.conversation.read())
        assert raised.value.broken == StreamBreak.closed()


@async_test
async def test_a_stream_the_gateway_ends_with_a_status_says_which() -> None:
    async with ScriptedPeer.listen() as peer:
        node = await opened(peer)
        node.seen.finish(RpcCode.UNAVAILABLE.value, "draining")
        with pytest.raises(StreamBroke) as raised:
            await bounded("the end", node.conversation.read())
        assert raised.value.broken == StreamBreak.rpc(RpcCode.UNAVAILABLE, "draining")


@async_test
async def test_a_connection_lost_is_a_stream_that_closed() -> None:
    async with ScriptedPeer.listen() as peer:
        node = await opened(peer)
        node.seen._connection.abort()
        with pytest.raises(StreamBroke) as raised:
            await bounded("the end", node.conversation.read())
        assert raised.value.broken == StreamBreak.closed()


@async_test
async def test_a_message_of_a_gateway_that_does_not_decode_is_an_internal_end_of_the_stream() -> (
    None
):
    async with ScriptedPeer.listen() as peer:
        node = await opened(peer)
        node.seen.send(b"\xff\xff\xff")
        with pytest.raises(StreamBroke) as raised:
            await bounded("the end", node.conversation.read())
        broken = raised.value.broken
        assert broken.message.startswith(
            "the gateway ended the call's stream Internal: failed to decode"
        )


@async_test
async def test_a_stream_that_carries_nothing_for_three_intervals_is_a_gateway_that_is_gone() -> (
    None
):
    async with ScriptedPeer.listen() as peer:
        node = await opened(peer)
        node.send(g.accepted(keepalive=10.0))
        await bounded("the frame", node.conversation.read())
        reading = asyncio.ensure_future(node.conversation.read())
        await node.clock.until_asleep(waits.KEEPALIVE_SILENCE)
        node.clock.advance(29.5)
        assert node.clock.asleep(waits.KEEPALIVE_SILENCE) == 1
        node.clock.advance(0.5)
        with pytest.raises(StreamBroke) as raised:
            await bounded("the silence", reading)
        assert raised.value.broken == StreamBreak.silent(30)


@async_test
async def test_every_frame_starts_the_wait_for_the_next_again() -> None:
    async with ScriptedPeer.listen() as peer:
        node = await opened(peer)
        node.send(g.accepted(keepalive=10.0))
        await bounded("the frame", node.conversation.read())
        reading = asyncio.ensure_future(node.conversation.read())
        await node.clock.until_asleep(waits.KEEPALIVE_SILENCE)
        first = node.clock.started(waits.KEEPALIVE_SILENCE)
        node.clock.advance(29.0)
        node.send(g.keepalive())
        await node.clock.until_started(waits.KEEPALIVE_SILENCE, first + 1)
        node.clock.advance(29.0)
        assert not reading.done()
        assert node.clock.asleep(waits.KEEPALIVE_SILENCE) == 1
        node.send(g.final(payload=b"late"))
        assert await bounded("the frame", reading) == Completed(Response(b"late"))


@async_test
async def test_a_caller_that_detaches_says_so_and_waits_for_the_stream_to_close() -> None:
    async with ScriptedPeer.listen() as peer:
        node = await opened(peer)
        detaching = asyncio.ensure_future(node.conversation.detach())
        frame = pb.InvokeClientFrame.FromString(await node.seen.message())
        assert frame.WhichOneof("frame") == "detach"
        assert not detaching.done()
        node.seen.finish(0)
        await bounded("the detach", detaching)


@async_test
async def test_a_detached_stream_the_gateway_did_not_close_is_reset_when_the_grace_is_over() -> (
    None
):
    async with ScriptedPeer.listen() as peer:
        node = await opened(peer)
        detaching = asyncio.ensure_future(node.conversation.detach())
        await node.seen.message()
        await node.clock.until_asleep(waits.DETACH_GRACE)
        node.clock.advance(5.0)
        await bounded("the detach", detaching)
        reset = await bounded("the reset", node.seen.reset_by_client())
        assert reset is h2.errors.ErrorCodes.CANCEL


@async_test
async def test_a_gateway_that_does_not_close_a_detached_stream_is_waited_on_five_seconds() -> None:
    async with ScriptedPeer.listen() as peer:
        node = await opened(peer)
        detaching = asyncio.ensure_future(node.conversation.detach())
        await node.seen.message()
        await node.clock.until_asleep(waits.DETACH_GRACE)
        node.clock.advance(4.5)
        assert node.clock.asleep(waits.DETACH_GRACE) == 1
        node.clock.advance(0.5)
        await bounded("the detach", detaching)


@async_test
async def test_an_attach_detaches_with_the_frame_of_an_attach() -> None:
    async with ScriptedPeer.listen() as peer:
        clock = ManualTime()
        time = Time(clock)
        connection = await bounded(
            "the connection",
            Connection.open(Target(peer.listening.host, peer.listening.port), time=time),
        )
        node = await peer.connection()
        starting = asyncio.ensure_future(
            open_call(connection, PATH, pb.AttachClientFrame(header=pb.AttachHeader()), {})
        )
        seen = await node.request()
        await seen.message()
        seen.respond()
        conversation = Conversation.of_attach(
            await bounded("the call", starting), time, generation=None
        )
        detaching = asyncio.ensure_future(conversation.detach())
        frame = pb.AttachClientFrame.FromString(await seen.message())
        assert frame.WhichOneof("frame") == "detach"
        seen.finish(0)
        await bounded("the detach", detaching)
        assert conversation.generation is None


@async_test
async def test_a_conversation_closed_ends_its_stream_and_the_connection_it_owns() -> None:
    async with ScriptedPeer.listen() as peer:
        node = await opened(peer, owned=True)
        await node.conversation.aclose()
        assert await node.seen.reset_by_client() is not None
        await node.connection.until_lost()


@async_test
async def test_a_conversation_closed_leaves_the_connection_it_does_not_own() -> None:
    async with ScriptedPeer.listen() as peer:
        node = await opened(peer)
        await node.conversation.aclose()
        assert node.connection.is_usable
        await node.connection.aclose()


@async_test
async def test_a_detach_on_a_connection_that_is_closed_is_a_detach_all_the_same() -> None:
    async with ScriptedPeer.listen() as peer:
        node = await opened(peer)
        await node.connection.aclose()
        await bounded("the detach", node.conversation.detach())


@async_test
async def test_a_detach_whose_stream_breaks_while_waiting_for_it_to_close_is_a_detach() -> None:
    async with ScriptedPeer.listen() as peer:
        clock = ManualTime()
        time = Time(clock)
        connection = await bounded(
            "the connection",
            Connection.open(Target(peer.listening.host, peer.listening.port), time=time),
        )
        peer_node = await peer.connection()
        starting = asyncio.ensure_future(open_call(connection, PATH, FIRST, {}))
        seen = await peer_node.request()
        await seen.message()
        seen.respond()
        conversation = Conversation.of_invoke(
            await bounded("the call", starting), time, generation=None
        )
        detaching = asyncio.ensure_future(conversation.detach())
        await seen.message()
        peer_node.abort()
        await bounded("the detach", detaching)


@async_test
async def test_a_detach_reads_what_the_gateway_still_sends_until_it_closes_the_stream() -> None:
    async with ScriptedPeer.listen() as peer:
        node = await opened(peer)
        detaching = asyncio.ensure_future(node.conversation.detach())
        await node.seen.message()
        node.send(g.keepalive())
        node.seen.finish(0)
        await bounded("the detach", detaching)
