"""The decision to send a call again, which taken wrongly runs an op twice.

A request that may have reached a node is submitted again only when the op can be told it is the
same call: a key the contract marks, kept for every submission. A request that provably never
reached one is sent once more whatever the op is. Each test holds one side of that line open and
reads the other after the caller had its chance to cross it.
"""

from __future__ import annotations

import asyncio

import h2.errors
import pytest

from ostrel import waits
from ostrel.backoff import ReconnectBackoff
from ostrel.bounds import Bounds
from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.outcome import CallFailed, Executed, OutcomeCode, _Break, _Why
from support import gateway as g
from support.aio import async_test, bounded
from support.ops import item_bytes, keyed_op, op_of
from support.outcomes import break_of, interruption_of
from support.peer import ScriptedPeer
from support.wired import Wired

REQUEST = pb.Item(payload=b"order")


def key_of(header: pb.CallHeader) -> str:
    return header.idempotency_key


@async_test
async def test_a_call_that_may_have_been_written_is_not_submitted_again_unless_recognisable() -> (
    None
):
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        calling = asyncio.ensure_future(wired.ostrel().call(op_of(), REQUEST))
        node = await wired.node()
        await node.invoke()
        node.node.abort()
        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", calling)
        assert (raised.value.code, raised.value.executed) == (
            OutcomeCode.UNAVAILABLE,
            Executed.UNKNOWN,
        )
        assert (wired.dials, peer.connections_made()) == (1, 1)
        assert wired.clock.started(waits.RESUBMISSION_BACKOFF) == 0


@async_test
async def test_a_recognisable_call_is_submitted_again_with_the_same_key() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        calling = asyncio.ensure_future(wired.ostrel().call(keyed_op(), REQUEST))
        first_node = await wired.node()
        first = await first_node.invoke()
        first_node.node.abort()
        await wired.clock.until_asleep(waits.RESUBMISSION_BACKOFF)
        wired.clock.advance(0.1)
        second = await (await wired.node()).invoke()
        assert key_of(second.header) == key_of(first.header) != ""
        assert second.header.client_request_id == first.header.client_request_id
        assert second.header.payload == first.header.payload
        second.accept()
        second.send(g.final(payload=item_bytes(seq=4)))
        assert await bounded("the response", calling) == pb.Item(seq=4)
        assert peer.connections_made() == 2


@async_test
async def test_a_call_naming_a_key_of_an_op_that_is_not_marked_is_not_submitted_again() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        calling = asyncio.ensure_future(
            wired.ostrel().call(op_of(keying="header"), REQUEST, idempotency_key="k-1")
        )
        node = await wired.node()
        await node.invoke()
        node.node.abort()
        with pytest.raises(CallFailed):
            await bounded("the failure", calling)
        assert (wired.dials, peer.connections_made()) == (1, 1)


@async_test
async def test_a_recognisable_call_is_submitted_four_times_in_all_and_waits_between() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        calling = asyncio.ensure_future(wired.ostrel().call(keyed_op(), REQUEST))
        keys = set()
        for submission in range(1, 5):
            node = await wired.node()
            keys.add(key_of((await node.invoke()).header))
            node.node.abort()
            if submission < 4:
                await wired.clock.until_asleep(waits.RESUBMISSION_BACKOFF)
                assert wired.clock.ended(waits.RESUBMISSION_BACKOFF) == submission - 1
                wired.clock.advance(0.1 * 2 ** (submission - 1))
        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", calling)
        assert raised.value.code is OutcomeCode.UNAVAILABLE
        assert len(keys) == 1
        assert (wired.dials, peer.connections_made()) == (4, 4)


@async_test
async def test_a_request_proven_never_written_is_sent_once_more_whatever_the_call_is() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        wired.fail_dials.append(ConnectionRefusedError("nobody home"))
        calling = asyncio.ensure_future(wired.ostrel().call(op_of(), REQUEST))
        invocation = await (await wired.node()).invoke()
        invocation.accept()
        invocation.send(g.final())
        await bounded("the response", calling)
        assert wired.dials == 2
        assert wired.clock.started(waits.RESUBMISSION_BACKOFF) == 0


@async_test
async def test_a_stream_the_peer_refused_is_sent_once_more_on_a_connection_of_its_own() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        calling = asyncio.ensure_future(wired.ostrel().call(op_of(), REQUEST))
        first = await (await wired.node()).invoke()
        first.stream.reset(h2.errors.ErrorCodes.REFUSED_STREAM)
        second = await (await wired.node()).invoke()
        assert second.header == first.header
        second.accept()
        second.send(g.final())
        await bounded("the response", calling)
        assert peer.connections_made() == 2


@async_test
async def test_a_call_never_written_twice_is_not_sent_a_third_time() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        wired.fail_dials.extend([ConnectionRefusedError("one"), ConnectionRefusedError("two")])
        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", wired.ostrel().call(op_of(), REQUEST))
        assert (raised.value.code, raised.value.executed) == (OutcomeCode.UNAVAILABLE, Executed.NO)
        assert wired.dials == 2


@async_test
async def test_a_call_that_may_have_been_written_is_not_known_to_be_unexecuted() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        calling = asyncio.ensure_future(wired.ostrel().call(op_of(), REQUEST))
        node = await wired.node()
        await node.invoke()
        node.node.abort()
        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", calling)
        assert (raised.value.code, raised.value.executed) == (
            OutcomeCode.UNAVAILABLE,
            Executed.UNKNOWN,
        )


@async_test
async def test_a_recognisable_call_never_written_is_sent_twice_in_each_of_its_submissions() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        wired.fail_dials.extend(ConnectionRefusedError("no") for _ in range(10))
        calling = asyncio.ensure_future(wired.ostrel().call(keyed_op(), REQUEST))
        for submission in range(1, 4):
            await wired.clock.until_asleep(waits.RESUBMISSION_BACKOFF)
            wired.clock.advance(0.1 * 2 ** (submission - 1))
        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", calling)
        assert (raised.value.code, raised.value.executed) == (OutcomeCode.UNAVAILABLE, Executed.NO)
        assert wired.dials == 8


@async_test
async def test_a_keyed_call_with_one_submission_possibly_written_stays_unknown() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        calling = asyncio.ensure_future(wired.ostrel().call(keyed_op(), REQUEST))
        node = await wired.node()
        await node.invoke()
        wired.fail_dials.extend(ConnectionRefusedError("no") for _ in range(10))
        node.node.abort()
        for submission in range(1, 4):
            await wired.clock.until_asleep(waits.RESUBMISSION_BACKOFF)
            wired.clock.advance(0.1 * 2 ** (submission - 1))
        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", calling)
        assert (raised.value.code, raised.value.executed) == (
            OutcomeCode.UNAVAILABLE,
            Executed.UNKNOWN,
        )
        assert break_of(raised.value).kind is not _Break.NEVER_WRITTEN
        assert wired.dials == 7


@async_test
async def test_a_gateway_that_goes_silent_before_it_accepts_is_not_submitted_to_again() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        calling = asyncio.ensure_future(wired.ostrel().call(keyed_op(), REQUEST))
        node = await wired.node()
        invocation = await node.invoke()
        invocation.respond()
        await wired.clock.until_asleep(waits.KEEPALIVE_SILENCE)
        wired.clock.advance(90.0)
        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", calling)
        assert break_of(raised.value).kind is _Break.SILENT
        assert break_of(raised.value).arguments == (90,)
        assert (wired.dials, peer.connections_made()) == (1, 1)
        assert wired.clock.started(waits.RESUBMISSION_BACKOFF) == 0


@async_test
async def test_a_stream_moved_before_accepting_is_submitted_again_when_recognisable() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        calling = asyncio.ensure_future(wired.ostrel().call(keyed_op(), REQUEST))
        node = await wired.node()
        first = await node.invoke()
        first.respond()
        first.send(g.moved("draining"))
        await wired.clock.until_asleep(waits.RESUBMISSION_BACKOFF)
        wired.clock.advance(0.1)
        second = await (await wired.node()).invoke()
        assert key_of(second.header) == key_of(first.header)
        second.accept()
        second.send(g.final())
        await bounded("the response", calling)


@async_test
async def test_a_stream_moved_before_accepting_is_not_submitted_again_otherwise() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        calling = asyncio.ensure_future(wired.ostrel().call(op_of(), REQUEST))
        node = await wired.node()
        first = await node.invoke()
        first.respond()
        first.send(g.moved("draining"))
        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", calling)
        assert break_of(raised.value).kind is _Break.MOVED
        assert wired.clock.started(waits.RESUBMISSION_BACKOFF) == 0
        assert (wired.dials, peer.connections_made()) == (1, 1)


@async_test
async def test_a_node_that_answers_nothing_is_given_up_and_the_call_sent_again() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        calling = asyncio.ensure_future(wired.ostrel().call(keyed_op(), REQUEST))
        first_node = await wired.node()
        first = await first_node.invoke()
        await wired.clock.until_asleep(waits.RPC_ATTEMPT)
        wired.clock.advance(10.0)
        await wired.clock.until_asleep(waits.RESUBMISSION_BACKOFF)
        wired.clock.advance(0.1)
        second = await (await wired.node()).invoke()
        assert key_of(second.header) == key_of(first.header)
        await bounded("the first connection to close", first_node.node.until_closed())
        second.accept()
        second.send(g.final())
        await bounded("the response", calling)


@async_test
async def test_a_break_closes_the_connection_the_call_was_written_on() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        calling = asyncio.ensure_future(wired.ostrel().call(keyed_op(), REQUEST))
        first_node = await wired.node()
        first = await first_node.invoke()
        first.respond()
        first.send(g.moved("draining"))
        await wired.clock.until_asleep(waits.RESUBMISSION_BACKOFF)
        await bounded("the first connection to close", first_node.node.until_closed())
        wired.clock.advance(0.1)
        second = await (await wired.node()).invoke()
        second.accept()
        second.send(g.final())
        await bounded("the response", calling)


class Slow(ReconnectBackoff):
    def after(self, failures: int) -> float:  # noqa: ARG002
        return 120.0


@async_test
async def test_a_submission_is_given_up_when_the_window_of_resubmission_closes() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        calling = asyncio.ensure_future(wired.ostrel().call(keyed_op(), REQUEST))
        node = await wired.node()
        await node.invoke()
        node.node.abort()
        await wired.clock.until_asleep(waits.RESUBMISSION_BACKOFF)
        wired.hold_dial = asyncio.Event()
        wired.clock.advance(0.1)
        await wired.clock.until_asleep(waits.RESUBMISSION_WINDOW)
        wired.clock.advance(59.8)
        assert wired.clock.asleep(waits.RESUBMISSION_WINDOW) == 1
        assert not calling.done()
        wired.clock.advance(0.1)
        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", calling)
        assert raised.value.code is OutcomeCode.UNAVAILABLE
        assert interruption_of(raised.value).why is _Why.BEFORE_ACCEPTED
        assert wired.dials == 2


@async_test
async def test_a_submission_the_window_cut_after_its_header_was_written_may_have_run() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        wired.fail_dials.extend([ConnectionRefusedError("one"), ConnectionRefusedError("two")])
        calling = asyncio.ensure_future(wired.ostrel().call(keyed_op(), REQUEST))
        await wired.clock.until_asleep(waits.RESUBMISSION_BACKOFF)
        wired.clock.advance(0.1)
        await (await wired.node()).invoke()
        await wired.clock.until_asleep(waits.RESUBMISSION_WINDOW)
        wired.clock.advance(59.9)
        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", calling)
        assert (raised.value.code, raised.value.executed) == (
            OutcomeCode.UNAVAILABLE,
            Executed.UNKNOWN,
        )
        assert break_of(raised.value).kind is not _Break.NEVER_WRITTEN


@async_test
async def test_a_submission_after_the_first_has_only_the_time_the_call_has_left() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        calling = asyncio.ensure_future(wired.ostrel().call(keyed_op(), REQUEST, timeout=10.0))
        node = await wired.node()
        first = await node.invoke()
        assert (first.header.timeout.seconds, first.header.timeout.nanos) == (10, 0)
        node.node.abort()
        await wired.clock.until_asleep(waits.RESUBMISSION_BACKOFF)
        wired.clock.advance(0.1)
        second = await (await wired.node()).invoke()
        assert (second.header.timeout.seconds, second.header.timeout.nanos) == (9, 900_000_000)
        second.accept()
        second.send(g.final())
        await bounded("the response", calling)


@async_test
async def test_a_call_whose_timeout_passes_before_a_node_takes_it_is_a_deadline_failure() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        wired.hold_dial = asyncio.Event()
        calling = asyncio.ensure_future(wired.ostrel().call(keyed_op(), REQUEST, timeout=2.0))
        await wired.clock.until_asleep(waits.CALL_DEADLINE)
        wired.clock.advance(1.5)
        assert not calling.done()
        wired.clock.advance(0.5)
        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", calling)
        assert raised.value.code is OutcomeCode.DEADLINE_EXCEEDED


@async_test
async def test_a_wait_between_submissions_ends_with_the_deadline_when_that_comes_first() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer, bounds=Bounds().with_attempt(5.0))
        calling = asyncio.ensure_future(wired.ostrel().call(keyed_op(), REQUEST, timeout=0.05))
        node = await wired.node()
        await node.invoke()
        node.node.abort()
        await wired.clock.until_asleep(waits.RESUBMISSION_BACKOFF)
        wired.clock.advance(0.05)
        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", calling)
        assert raised.value.code is OutcomeCode.DEADLINE_EXCEEDED
        assert peer.connections_made() == 1


@async_test
async def test_a_wait_between_submissions_ends_with_the_window_when_that_comes_first() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer, bounds=Bounds().with_attempt(5.0))
        calling = asyncio.ensure_future(wired.ostrel().call(keyed_op(), REQUEST))
        node = await wired.node()
        await node.invoke()
        node.node.abort()
        wired.gateway.backoff = Slow(lambda _window: 0.0)
        await wired.clock.until_asleep(waits.RESUBMISSION_BACKOFF)
        wired.clock.advance(60.0)
        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", calling)
        assert raised.value.code is OutcomeCode.UNAVAILABLE
        assert peer.connections_made() == 1


@async_test
async def test_a_resubmission_with_no_token_ends_with_the_break_before_it() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        calling = asyncio.ensure_future(wired.ostrel().call(keyed_op(), REQUEST))
        node = await wired.node()
        await node.invoke()
        node.node.abort()
        await wired.clock.until_asleep(waits.RESUBMISSION_BACKOFF)
        wired.tokens.renew()
        wired.issued.failure = g.empty_assertion()
        wired.clock.advance(0.1)
        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", calling)
        assert raised.value.code is OutcomeCode.UNAVAILABLE
        assert interruption_of(raised.value).why is _Why.BEFORE_ACCEPTED
        assert peer.connections_made() == 1


@async_test
async def test_a_recognisable_call_the_gateway_refuses_for_good_is_not_submitted_again() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        calling = asyncio.ensure_future(wired.ostrel().call(keyed_op(), REQUEST))
        node = await wired.node()
        (await node.invoke()).end(5, "no such op")
        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", calling)
        assert raised.value.code is OutcomeCode.UNAVAILABLE
        assert wired.clock.started(waits.RESUBMISSION_BACKOFF) == 0
        assert peer.connections_made() == 1


@async_test
async def test_a_recognisable_call_with_no_token_at_the_first_submission_is_never_sent() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        wired.issued.failure = g.empty_assertion()
        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", wired.ostrel().call(keyed_op(), REQUEST))
        assert raised.value.code is OutcomeCode.REJECTED
        assert (wired.dials, peer.connections_made()) == (0, 0)


@async_test
async def test_a_call_whose_timeout_is_less_than_a_microsecond_is_a_deadline_failure_unsent() -> (
    None
):
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", wired.ostrel().call(keyed_op(), REQUEST, timeout=4e-7))
        assert raised.value.code is OutcomeCode.DEADLINE_EXCEEDED
        assert wired.dials == 0
