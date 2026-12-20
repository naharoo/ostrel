"""A program that holds no stub assembles its calls and joins any call: the seams it uses."""

from __future__ import annotations

import asyncio

import pytest

from ostrel.call import assemble
from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.handle import Branches, Collected
from ostrel.outcome import CallFailed, OutcomeCode, Response
from support import gateway as g
from support.aio import async_test, bounded
from support.ops import broadcast_op, item_bytes, op_of
from support.peer import ScriptedPeer
from support.wired import Wired


def test_a_hand_built_call_carries_what_its_assembler_says_of_it() -> None:
    call = assemble(
        b"hello",
        contract=("acme.orders.v1.Orders/Create", "acme.Create", "sha256:abc"),
        options={"timeout": 5.0, "target_group": "eu", "metadata": {"a": "b"}},
        wall=1000.0,
        keying=("k-1", True),
    )
    header = call.header()
    assert (header.op, header.payload, header.type_name) == (
        "acme.orders.v1.Orders/Create",
        b"hello",
        "acme.Create",
    )
    assert (header.descriptor_hash, header.idempotency_key) == ("sha256:abc", "k-1")
    assert (header.target_group, dict(header.metadata)) == ("eu", {"a": "b"})
    assert call.is_keyed
    assert header.timeout.seconds == 5


@pytest.mark.parametrize(
    "options",
    [
        {"timeout": 0.0},
        {"on_behalf_of": "a b"},
        {"target_group": "-"},
        {"metadata": {"ostrel-x": "y"}},
    ],
)
def test_a_hand_built_call_with_an_option_no_call_may_have_is_refused(
    options: dict[str, object],
) -> None:
    with pytest.raises(CallFailed) as raised:
        assemble(
            b"",
            contract=("a.v1.B/C", "", ""),
            options=options,  # type: ignore[arg-type]
            wall=1.0,
            keying=("", False),
        )
    assert raised.value.code is OutcomeCode.REJECTED


@async_test
async def test_a_call_assembled_by_hand_is_submitted_as_it_says_it_may_be() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        call = assemble(
            b"x",
            contract=(op_of().id, "", ""),
            options={},
            wall=1000.0,
            keying=("", False),
        )
        submitting = asyncio.ensure_future(wired.ostrel().submit(op_of(), call))
        invocation = await (await wired.node()).invoke()
        assert invocation.header.payload == b"x"
        invocation.accept()
        handle = await bounded("the handle", submitting)
        invocation.send(g.final(payload=item_bytes(seq=2)))
        assert await bounded("the result", handle.result()) == pb.Item(seq=2)


@async_test
async def test_an_attach_that_expects_no_op_names_none() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        attaching = asyncio.ensure_future(wired.ostrel().attach(op_of(), g.CALL, expecting=False))
        attach = await (await wired.node()).attach()
        assert attach.attached.expected_op == ""
        attach.respond()
        attach.send(g.final(payload=item_bytes(seq=1)))
        attachment = await bounded("the attachment", attaching)
        assert attachment.completion == Response(item_bytes(seq=1))


@async_test
async def test_a_broadcast_joined_while_it_runs_yields_its_branches() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        attaching = asyncio.ensure_future(wired.ostrel().attach_branches(broadcast_op(), g.CALL))
        attach = await (await wired.node()).attach()
        assert attach.attached.expected_op == broadcast_op().id
        assert "broadcast" in attach.metadata["ostrel-capabilities"]
        attach.accept()
        branches = await bounded("the branches", attaching)
        assert isinstance(branches, Branches)
        attach.send(g.branch_frame("eu"))
        attach.send(g.final(branches=[g.branch("eu")]))
        collected = await bounded("the collected call", branches.collect())
        assert [branch.group for branch in collected.branches] == ["eu"]


@async_test
async def test_a_broadcast_joined_after_it_ended_is_collected_with_its_branches() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        attaching = asyncio.ensure_future(wired.ostrel().attach_branches(broadcast_op(), g.CALL))
        attach = await (await wired.node()).attach()
        attach.respond()
        attach.send(g.final(branches=[g.branch("eu"), g.branch("us")]))
        collected = await bounded("the collected call", attaching)
        assert isinstance(collected, Collected)
        assert collected.outcome == Response(b"")
        assert [branch.group for branch in collected.branches] == ["eu", "us"]


@async_test
async def test_a_broadcast_joined_after_it_ended_with_a_branch_without_outcome_is_a_violation() -> (
    None
):
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        attaching = asyncio.ensure_future(wired.ostrel().attach_branches(broadcast_op(), g.CALL))
        attach = await (await wired.node()).attach()
        attach.respond()
        attach.send(g.final(branches=[pb.BranchResult(group="eu")]))
        collected = await bounded("the collected call", attaching)
        assert isinstance(collected, Collected)
        assert isinstance(collected.outcome, CallFailed)
        assert collected.outcome.code is OutcomeCode.INTERNAL
        assert collected.branches == []
