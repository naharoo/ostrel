"""What a program reaches by `import ostrel`: a responder is served through the client, and every
name the stubs and a handler use is exported."""

from __future__ import annotations

import asyncio
import re
from pathlib import Path

import pytest

import ostrel
from support import session_frames as s
from support.aio import async_test, bounded
from support.handlers_kit import CREATE, DESCRIPTOR, HASH
from support.peer import ScriptedPeer
from support.serving import accepted
from support.wired import Wired

GOLDEN = (
    Path(__file__).resolve().parents[3]
    / "crates/ostrel-codegen/tests/golden/python/acme/orders/v1/orders_ostrel.py"
)

RESPONDER_NAMES = {
    "AttributeValue",
    "Attributes",
    "Cancelled",
    "CancelReported",
    "Ctx",
    "DeclaredReply",
    "ForwardedToken",
    "Handled",
    "Handler",
    "HandlerCancelled",
    "Handlers",
    "HandlersError",
    "HandlersFault",
    "Identity",
    "Incoming",
    "IncomingError",
    "IncomingFault",
    "InstanceLabels",
    "InstanceLabelsError",
    "InstanceLabelsFault",
    "ItemSendError",
    "RawIncoming",
    "RawSender",
    "Ready",
    "RegistrationError",
    "RegistrationFault",
    "Response",
    "SendFault",
    "Sender",
    "Serve",
    "ServeError",
    "ServeFault",
    "SessionViolation",
    "SessionViolationKind",
    "StreamKind",
    "Undeclared",
    "UndeclaredError",
    "channel_handler",
    "request_stream_handler",
    "stream_request_handler",
    "unary_handler",
}


async def echo(_ctx: ostrel.Ctx, payload: bytes) -> ostrel.Response:
    return ostrel.Response(payload)


async def stopped(event: asyncio.Event) -> None:
    await event.wait()


def contract() -> ostrel.Handlers:
    return ostrel.Handlers(
        content_hash=HASH, descriptor_set=DESCRIPTOR, entries=[ostrel.Handler.unary(CREATE, echo)]
    )


def test_every_name_of_the_package_is_there_and_none_is_listed_twice() -> None:
    assert [name for name in ostrel.__all__ if not hasattr(ostrel, name)] == []
    assert len(set(ostrel.__all__)) == len(ostrel.__all__)


def test_every_name_a_responder_needs_is_exported() -> None:
    assert RESPONDER_NAMES - set(ostrel.__all__) == set()


def test_every_name_the_generated_stub_reads_from_the_sdk_is_exported() -> None:
    used = set(re.findall(r"_sdk\.([A-Za-z_]+)", GOLDEN.read_text(encoding="utf-8")))

    assert used - set(ostrel.__all__) == set()


def test_the_names_are_the_objects_of_the_modules_that_define_them() -> None:
    from ostrel.responder.serve import Serve as Defined  # noqa: PLC0415

    assert ostrel.Serve is Defined


@async_test
async def test_a_client_serves_handlers_which_the_node_registers_and_the_program_awaits() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        serve = wired.ostrel().serve(contract()).group("orders").capacity(2)
        ready = serve.ready()
        stop = asyncio.Event()
        running = asyncio.ensure_future(serve.run_until(stopped(stop)))

        node = await accepted(wired)
        node.send(s.welcome())
        register = (await node.next_of("register")).register
        node.send(s.registered())
        await node.next_of("grant")
        await bounded("the node to hold the registration", ready.wait())

        assert isinstance(serve, ostrel.Serve)
        assert isinstance(ready, ostrel.Ready)
        assert (register.group, register.capacity, list(register.ops)) == ("orders", 2, [CREATE])
        stop.set()
        await node.next_of("drain")
        node.send(s.drained())
        node.end()
        await bounded("the responder to end", running)


@async_test
async def test_a_responder_the_node_refuses_fails_its_ready_with_the_serve_error() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        serve = wired.ostrel().serve(contract()).group("orders").capacity(2)
        ready = serve.ready()
        running = asyncio.ensure_future(serve.run())

        node = await accepted(wired)
        node.send(s.welcome())
        await node.next_of("register")
        node.send(s.register_failed(violations=["no"]))

        with pytest.raises(ostrel.ServeError) as heard:
            await bounded("the refusal", ready.wait())

        assert heard.value.fault is ostrel.ServeFault.REGISTRATION_REFUSED
        running.cancel()


def test_the_kinds_of_cancellation_a_handler_tells_apart_are_the_ones_the_union_names() -> None:
    from typing import get_args  # noqa: PLC0415

    from ostrel import responder  # noqa: PLC0415

    kinds = {getattr(responder, name) for name in responder.__all__ if name != "Cancelled"}

    assert kinds == set(get_args(ostrel.Cancelled))
    assert responder.Cancelled is ostrel.Cancelled


@async_test
async def test_a_responder_served_with_no_group_is_refused_before_it_reaches_a_node() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)

        with pytest.raises(ostrel.ServeError) as heard:
            await bounded("the refusal", wired.ostrel().serve(contract()).capacity(2).run())

        assert heard.value.fault is ostrel.ServeFault.REGISTRATION
        assert peer.connections_made() == 0


REFUSAL = "the credential `r_1` of the tenant: expired; ask again"


@async_test
async def test_a_session_the_node_refuses_carries_its_message_as_a_field_and_in_the_text() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        serve = wired.ostrel().serve(contract()).group("orders").capacity(2)
        ready = serve.ready()
        running = asyncio.ensure_future(serve.run())

        node = await accepted(wired)
        node.end(ostrel.RpcCode.PERMISSION_DENIED.value, REFUSAL)

        with pytest.raises(ostrel.ServeError) as heard:
            await bounded("the refusal", running)
        with pytest.raises(ostrel.ServeError) as at_ready:
            await bounded("the refusal", ready.wait())

        for error in (heard.value, at_ready.value):
            assert error.fault is ostrel.ServeFault.REFUSED
            assert error.code is ostrel.RpcCode.PERMISSION_DENIED
            assert error.message == REFUSAL
            assert REFUSAL in str(error)
            assert str(error) != REFUSAL


@async_test
async def test_a_session_the_node_ends_for_good_while_open_carries_its_message_too() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        serve = wired.ostrel().serve(contract()).group("orders").capacity(2)
        running = asyncio.ensure_future(serve.run())

        node = await accepted(wired)
        node.send(s.welcome())
        await node.next_of("register")
        node.send(s.registered())
        await node.next_of("grant")
        node.end(ostrel.RpcCode.PERMISSION_DENIED.value, REFUSAL)

        with pytest.raises(ostrel.ServeError) as heard:
            await bounded("the refusal", running)
        assert heard.value.message == REFUSAL


def test_a_fault_that_is_no_refusal_of_the_session_has_no_message_field() -> None:
    error = ostrel.ServeError.stopped_before_ready()
    assert error.message is None
