"""A Broadcast: each group's branch as it ends, and the call decided with all of them."""

from __future__ import annotations

import asyncio
from typing import TYPE_CHECKING

import pytest

from ostrel import waits
from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.outcome import CallFailed, OutcomeCode, Response, Violation
from support import gateway as g
from support.aio import async_test, bounded
from support.ops import broadcast_op, item_bytes
from support.outcomes import violation_of
from support.peer import ScriptedPeer
from support.wired import Wired

if TYPE_CHECKING:
    from ostrel.conversation import Progress
    from ostrel.handle import Branches
    from support.gateway import GatewayNode, Invocation

REQUEST = pb.Item(payload=b"notice")


async def started(wired: Wired) -> tuple[Branches[pb.Item], Invocation, GatewayNode]:
    starting = asyncio.ensure_future(wired.ostrel().branches(broadcast_op(), REQUEST))
    node = await wired.node()
    invocation = await node.invoke()
    assert (
        invocation.metadata["ostrel-capabilities"]
        == "attach,broadcast,cancel_by_key,moved,progress"
    )
    invocation.accept()
    return await bounded("the branches", starting), invocation, node


def listed(*groups: str, payload: bytes = b"") -> list[pb.BranchResult]:
    return [g.branch(group, payload=payload) for group in groups]


@async_test
async def test_each_branch_is_yielded_as_it_ends_and_the_call_is_collected_with_all_of_them() -> (
    None
):
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        branches, invocation, _node = await started(wired)
        assert (branches.call_id, branches.deadline) == (g.CALL, g.DEADLINE)
        invocation.send(g.branch_frame("eu", payload=item_bytes(seq=1)))
        invocation.send(g.branch_frame("us", payload=item_bytes(seq=2)))
        invocation.send(
            g.final(
                payload=item_bytes(seq=9),
                branches=[
                    g.branch("eu", payload=item_bytes(seq=1)),
                    g.branch("us", payload=item_bytes(seq=2)),
                ],
            )
        )
        seen = [(branch.group, branch.result().seq) async for branch in branches]
        assert seen == [("eu", 1), ("us", 2)]
        collected = await bounded("the collected call", branches.collect())
        assert collected.outcome == Response(item_bytes(seq=9))
        assert collected.result().seq == 9
        assert [branch.group for branch in collected.branches] == ["eu", "us"]


@async_test
async def test_a_branch_the_decision_lists_that_no_frame_carried_is_yielded_once_it_is_read() -> (
    None
):
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        branches, invocation, _node = await started(wired)
        invocation.send(g.branch_frame("eu"))
        invocation.send(g.final(branches=listed("eu", "us")))
        assert [branch.group async for branch in branches] == ["eu", "us"]


@async_test
async def test_a_decision_that_lists_no_branch_decides_the_call_with_the_branches_received() -> (
    None
):
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        branches, invocation, _node = await started(wired)
        invocation.send(g.branch_frame("eu"))
        invocation.send(g.final())
        collected = await bounded("the collected call", branches.collect())
        assert [branch.group for branch in collected.branches] == ["eu"]


@async_test
async def test_a_branch_that_ended_in_failure_raises_when_its_result_is_read() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        branches, invocation, _node = await started(wired)
        invocation.send(g.branch_frame("eu", code=pb.UNAVAILABLE))
        invocation.send(g.final(pb.OK, branches=[g.branch("eu", code=pb.UNAVAILABLE)]))
        branch = await bounded("the branch", anext(branches))
        with pytest.raises(CallFailed) as raised:
            branch.result()
        assert raised.value.code is OutcomeCode.UNAVAILABLE


@async_test
async def test_a_branch_a_new_stream_repeats_is_yielded_once() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        branches, invocation, node = await started(wired)
        invocation.send(g.branch_frame("eu"))
        assert (await bounded("the branch", anext(branches))).group == "eu"
        reading = asyncio.ensure_future(branches.collect())
        invocation.end(0)
        await wired.clock.until_asleep(waits.REATTACH_BACKOFF)
        wired.clock.advance(0.1)
        attach = await node.attach()
        assert "broadcast" in attach.metadata["ostrel-capabilities"]
        attach.accept()
        attach.send(g.branch_frame("eu"))
        attach.send(g.branch_frame("us"))
        attach.send(g.final(branches=listed("eu", "us")))
        collected = await bounded("the collected call", reading)
        assert [branch.group for branch in collected.branches] == ["eu", "us"]
        assert collected.outcome == Response(b"")


@pytest.mark.parametrize(
    ("script", "named"),
    [
        ("repeated", Violation.BRANCH_REPEATED),
        ("changed", Violation.BRANCH_CHANGED),
        ("not-in-final", Violation.BRANCH_NOT_IN_FINAL),
        ("differs-from-final", Violation.BRANCH_DIFFERS_FROM_FINAL),
        ("without-outcome", Violation.BRANCH_WITHOUT_OUTCOME),
        ("listed-without-outcome", Violation.BRANCH_WITHOUT_OUTCOME),
    ],
)
@async_test
async def test_a_stream_that_breaks_the_rules_of_a_broadcast_ends_it_with_the_branches_it_sent(
    script: str, named: Violation
) -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        branches, invocation, node = await started(wired)
        invocation.send(g.branch_frame("eu", payload=b"a"))
        collecting = asyncio.ensure_future(branches.collect())
        if script == "repeated":
            invocation.send(g.branch_frame("eu", payload=b"a"))
        elif script == "changed":
            invocation.end(0)
            await wired.clock.until_asleep(waits.REATTACH_BACKOFF)
            wired.clock.advance(0.1)
            attach = await node.attach()
            attach.accept()
            attach.send(g.branch_frame("eu", payload=b"b"))
        elif script == "not-in-final":
            invocation.send(g.final(branches=listed("us")))
        elif script == "differs-from-final":
            invocation.send(g.final(branches=listed("eu", payload=b"b")))
        elif script == "without-outcome":
            invocation.send(pb.InvokeServerFrame(branch=pb.BranchResult(group="us")))
        else:
            invocation.send(
                g.final(branches=[g.branch("eu", payload=b"a"), pb.BranchResult(group="us")])
            )
        collected = await bounded("the collected call", collecting)
        assert isinstance(collected.outcome, CallFailed)
        assert collected.outcome.code is OutcomeCode.INTERNAL
        assert violation_of(collected.outcome).kind is named
        assert [branch.group for branch in collected.branches] == ["eu"]


@async_test
async def test_a_call_that_cannot_be_followed_is_collected_as_the_failure_it_ended_with() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        starting = asyncio.ensure_future(wired.ostrel().branches(broadcast_op(), REQUEST))
        invocation = await (await wired.node()).invoke()
        invocation.accept(deadline=wired.clock.wall() + 0.05)
        branches = await bounded("the branches", starting)
        invocation.send(g.branch_frame("eu"))
        collecting = asyncio.ensure_future(branches.collect())
        invocation.end(0)
        await wired.clock.until_asleep(waits.REATTACH_BACKOFF)
        wired.clock.advance(0.05)
        collected = await bounded("the collected call", collecting)
        assert isinstance(collected.outcome, CallFailed)
        assert collected.outcome.code is OutcomeCode.DEADLINE_EXCEEDED
        assert [branch.group for branch in collected.branches] == ["eu"]


@async_test
async def test_a_broadcast_the_gateway_ends_at_admission_is_collected_as_that_failure() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        collecting = asyncio.ensure_future(wired.ostrel().collect(broadcast_op(), REQUEST))
        invocation = await (await wired.node()).invoke()
        invocation.respond()
        invocation.send(g.final(pb.NO_RESPONDERS, executed=pb.NO))
        collected = await bounded("the collected call", collecting)
        assert isinstance(collected.outcome, CallFailed)
        assert collected.outcome.code is OutcomeCode.NO_RESPONDERS
        assert collected.branches == []
        with pytest.raises(CallFailed):
            collected.result()


@async_test
async def test_a_broadcast_collected_in_one_call_is_decided_with_its_branches() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        seen: list[Progress] = []
        collecting = asyncio.ensure_future(
            wired.ostrel().collect(broadcast_op(), REQUEST, on_progress=seen.append)
        )
        invocation = await (await wired.node()).invoke()
        invocation.accept()
        invocation.send(g.progress(5))
        invocation.send(g.final(branches=listed("eu")))
        collected = await bounded("the collected call", collecting)
        assert [branch.group for branch in collected.branches] == ["eu"]
        assert len(seen) == 1


@async_test
async def test_a_broadcast_the_gateway_ends_at_admission_raises_when_branches_are_asked_for() -> (
    None
):
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        starting = asyncio.ensure_future(wired.ostrel().branches(broadcast_op(), REQUEST))
        invocation = await (await wired.node()).invoke()
        invocation.respond()
        invocation.send(g.final(pb.REJECTED, executed=pb.NO))
        with pytest.raises(CallFailed):
            await bounded("the failure", starting)


@async_test
async def test_a_broadcast_is_cancelled_by_its_call_id() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        branches, _invocation, node = await started(wired)
        cancelling = asyncio.ensure_future(branches.cancel("enough"))
        seen = await bounded("the request", node.node.request())
        request = pb.CancelRequest.FromString(await seen.message())
        assert (request.call_id, request.reason) == (g.CALL, "enough")
        seen.respond()
        status = pb.CallStatus(
            call_id=g.CALL, op="acme.orders.v1.Notices/Announce", state=pb.RUNNING
        )
        seen.send(pb.CancelResponse(status=status).SerializeToString())
        seen.finish(0)
        await bounded("the snapshot", cancelling)


@async_test
async def test_a_handle_reads_a_call_as_a_broadcast_and_a_result_asked_twice_is_the_same() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        starting = asyncio.ensure_future(wired.ostrel().start(broadcast_op(), REQUEST))
        invocation = await (await wired.node()).invoke()
        invocation.accept()
        handle = await bounded("the handle", starting)
        invocation.send(g.final(payload=item_bytes(seq=4)))
        first = await bounded("the result", handle.result())
        assert await bounded("the result", handle.result()) == first == pb.Item(seq=4)
        assert handle.into_branches().call_id == g.CALL
