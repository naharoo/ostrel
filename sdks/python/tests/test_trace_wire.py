"""The trace headers the SDK itself writes on the wire, which `ostrel.propagation` encodes."""

from __future__ import annotations

import asyncio
from typing import TYPE_CHECKING

import pytest
from opentelemetry import baggage, trace
from opentelemetry import context as otel_context
from opentelemetry.baggage.propagation import W3CBaggagePropagator
from opentelemetry.trace import NonRecordingSpan, SpanContext, TraceFlags

from ostrel import waits
from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.propagation import handling
from support import gateway as g
from support.aio import async_test, bounded
from support.ops import broadcast_op, item_bytes, op_of
from support.peer import ScriptedPeer
from support.wired import Wired

if TYPE_CHECKING:
    from opentelemetry.context import Context

    from ostrel.handle import CallHandle

TRACE_ID = "4bf92f3577b34da6a3ce929d0e0e4736"
SPAN_ID = "00f067aa0ba902b7"
REQUEST = pb.Item(payload=b"order")
OP = op_of().id


def received(
    *, flags: str = "01", state: str = "", header: str = "", parent: str | None = None
) -> Context:
    """The context of a handler the node invoked with this trace."""
    sent = pb.TraceContext(
        traceparent=parent if parent is not None else f"00-{TRACE_ID}-{SPAN_ID}-{flags}",
        tracestate=state,
        baggage=header,
    )
    return handling(OP, g.CALL, sent)


def span_only(flags: int = 1) -> Context:
    context = SpanContext(
        int(TRACE_ID, 16), int(SPAN_ID, 16), is_remote=True, trace_flags=TraceFlags(flags)
    )
    return trace.set_span_in_context(NonRecordingSpan(context))


class Within:
    def __init__(self, context: Context) -> None:
        self._context = context
        self._token: object = None

    def __enter__(self) -> None:
        self._token = otel_context.attach(self._context)

    def __exit__(self, *_exit: object) -> None:
        otel_context.detach(self._token)  # type: ignore[arg-type]


async def header_of_a_call_made_in(context: Context) -> pb.CallHeader:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        with Within(context):
            calling = asyncio.ensure_future(wired.ostrel().call(op_of(), REQUEST))
            invocation = await (await wired.node()).invoke()
        invocation.accept()
        invocation.send(g.final(payload=item_bytes(seq=1)))
        await bounded("the response", calling)
        return invocation.header


async def trace_of_a_call_made_in(context: Context) -> pb.TraceContext:
    return (await header_of_a_call_made_in(context)).trace


@pytest.mark.parametrize("flags", ["00", "01", "03"])
@async_test
async def test_the_traceparent_is_the_strict_version_zero_form_with_the_flags_it_was_given(
    flags: str,
) -> None:
    sent = await trace_of_a_call_made_in(span_only(int(flags, 16)))

    assert sent.traceparent == f"00-{TRACE_ID}-{SPAN_ID}-{flags}"


@async_test
async def test_a_call_in_a_context_with_baggage_and_no_span_sends_only_the_baggage() -> None:
    header = await header_of_a_call_made_in(baggage.set_baggage("tenant", "acme"))

    assert header.HasField("trace")
    assert (header.trace.traceparent, header.trace.tracestate, header.trace.baggage) == (
        "",
        "",
        "tenant=acme",
    )


@async_test
async def test_a_call_in_a_context_with_neither_span_nor_baggage_has_no_trace_field() -> None:
    header = await header_of_a_call_made_in(otel_context.Context())

    assert not header.HasField("trace")


@async_test
async def test_no_trace_header_is_a_transport_header() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        with Within(span_only()):
            calling = asyncio.ensure_future(wired.ostrel().call(op_of(), REQUEST))
            invocation = await (await wired.node()).invoke()
        invocation.accept()
        invocation.send(g.final(payload=item_bytes(seq=1)))
        await bounded("the response", calling)
        assert {"traceparent", "tracestate", "baggage"}.isdisjoint(invocation.metadata)


@async_test
async def test_baggage_set_through_the_otel_api_is_sorted_and_percent_encoded_by_the_sdk() -> None:
    context = baggage.set_baggage("z", "a b")
    context = baggage.set_baggage("a", "é;x=1", context)

    sent = await trace_of_a_call_made_in(context)

    assert sent.baggage == "a=%C3%A9%3Bx%3D1,z=a%20b"


@async_test
async def test_the_sdk_does_not_encode_baggage_with_the_baggage_propagator_of_otel(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    context = baggage.set_baggage("z", "a b")
    context = baggage.set_baggage("a", "1", context)
    carrier: dict[str, str] = {}
    W3CBaggagePropagator().inject(carrier, context)

    def forbidden(*_arguments: object, **_keywords: object) -> None:
        pytest.fail("the baggage propagator of OpenTelemetry was used to encode")

    monkeypatch.setattr(W3CBaggagePropagator, "inject", forbidden)
    sent = await trace_of_a_call_made_in(context)

    assert sent.baggage == "a=1,z=a%20b"
    assert carrier["baggage"] != sent.baggage


@async_test
async def test_baggage_received_and_not_changed_is_forwarded_as_the_text_it_came_in() -> None:
    header = "tier = gold;p=1 , user=ana%20maria"

    sent = await trace_of_a_call_made_in(received(header=header))

    assert sent.baggage == header


@async_test
async def test_baggage_changed_after_it_was_received_is_sorted_with_the_properties_it_had() -> None:
    context = received(header="user=ana;p=1,tier=gold")
    context = baggage.set_baggage("zone", "eu", context)

    sent = await trace_of_a_call_made_in(context)

    assert sent.baggage == "tier=gold,user=ana;p=1,zone=eu"


@async_test
async def test_a_member_whose_value_changed_loses_the_properties_it_was_received_with() -> None:
    context = received(header="user=ana;p=1,tier=gold")
    context = baggage.set_baggage("user", "bo", context)

    sent = await trace_of_a_call_made_in(context)

    assert sent.baggage == "tier=gold,user=bo"


@async_test
async def test_a_key_that_is_not_a_token_is_not_sent() -> None:
    context = baggage.set_baggage("not a token", "1")
    context = baggage.set_baggage("ok", "2", context)

    sent = await trace_of_a_call_made_in(context)

    assert sent.baggage == "ok=2"


@async_test
async def test_a_tracestate_received_is_sent_as_the_members_the_rust_sdk_reads() -> None:
    sent = await trace_of_a_call_made_in(received(state=" vendor=a ,, other=b "))

    assert sent.tracestate == "vendor=a,other=b"


@async_test
async def test_a_tracestate_with_one_invalid_member_is_sent_as_none() -> None:
    sent = await trace_of_a_call_made_in(received(state="vendor=a,Bad Key=b"))

    assert sent.tracestate == ""


@async_test
async def test_a_traceparent_that_is_not_strict_starts_no_trace_and_is_not_forwarded() -> None:
    header = await header_of_a_call_made_in(received(parent=f"00-{TRACE_ID.upper()}-{SPAN_ID}-01"))

    assert not header.HasField("trace")


async def started(
    wired: Wired, context: Context
) -> tuple[asyncio.Future[CallHandle[pb.Item]], g.Invocation, g.GatewayNode]:
    with Within(context):
        starting = asyncio.ensure_future(wired.ostrel().start(op_of(), REQUEST))
        node = await wired.node()
        invocation = await node.invoke()
    invocation.accept()
    return starting, invocation, node


async def reattached(wired: Wired, node: g.GatewayNode) -> g.Invocation:
    await wired.clock.until_asleep(waits.REATTACH_BACKOFF)
    wired.clock.advance(0.1)
    return await node.attach()


@async_test
async def test_a_re_attach_names_the_trace_the_call_was_submitted_with_not_the_current_one() -> (
    None
):
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        starting, invocation, node = await started(wired, received(header="user=ana;p=1"))
        handle = await bounded("the handle", starting)
        waiting = asyncio.ensure_future(handle.result())

        invocation.end(0)
        attach = await reattached(wired, node)

        assert attach.attached.trace == invocation.header.trace
        assert attach.attached.trace.baggage == "user=ana;p=1"
        attach.accept()
        attach.send(g.final(payload=item_bytes(seq=1)))
        await bounded("the response", waiting)


@async_test
async def test_a_re_attach_of_a_call_made_in_no_trace_names_none() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        starting, invocation, node = await started(wired, otel_context.Context())
        handle = await bounded("the handle", starting)
        waiting = asyncio.ensure_future(handle.result())

        invocation.end(0)
        attach = await reattached(wired, node)

        assert not attach.attached.HasField("trace")
        attach.accept()
        attach.send(g.final(payload=item_bytes(seq=1)))
        await bounded("the response", waiting)


@async_test
async def test_the_first_attach_carries_the_current_context_and_the_one_after_a_break_none() -> (
    None
):
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        with Within(span_only()):
            attaching = asyncio.ensure_future(wired.ostrel().attach(op_of(), g.CALL))
            node = await wired.node()
            first = await node.attach()
        first.accept(attached=True)
        attachment = await bounded("the attachment", attaching)
        waiting = asyncio.ensure_future(attachment.result())

        first.end(0)
        again = await reattached(wired, node)

        assert first.attached.trace.traceparent == f"00-{TRACE_ID}-{SPAN_ID}-01"
        assert not again.attached.HasField("trace")
        again.accept()
        again.send(g.final(payload=item_bytes(seq=1)))
        await bounded("the response", waiting)


def test_a_cancel_and_a_get_call_have_no_trace_to_carry() -> None:
    assert "trace" not in pb.CancelRequest.DESCRIPTOR.fields_by_name
    assert "trace" not in pb.GetCallRequest.DESCRIPTOR.fields_by_name
    assert "trace" in pb.AttachHeader.DESCRIPTOR.fields_by_name


@async_test
async def test_a_re_attach_of_a_broadcast_names_the_trace_it_was_submitted_with() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        with Within(received(header="user=ana")):
            starting = asyncio.ensure_future(wired.ostrel().branches(broadcast_op(), REQUEST))
            node = await wired.node()
            invocation = await node.invoke()
        invocation.accept()
        branches = await bounded("the branches", starting)
        reading = asyncio.ensure_future(branches.collect())

        invocation.end(0)
        attach = await reattached(wired, node)

        assert attach.attached.trace == invocation.header.trace
        attach.accept()
        attach.send(g.final(branches=[g.branch("eu")]))
        await bounded("the collected call", reading)
