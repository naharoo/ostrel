"""The trace context a call carries from the application that makes it."""

from __future__ import annotations

import asyncio
import re

from opentelemetry import context as otel_context
from opentelemetry.baggage.propagation import W3CBaggagePropagator
from opentelemetry.trace.propagation.tracecontext import TraceContextTextMapPropagator

from ostrel.gateway.v1 import gateway_pb2 as pb
from support import gateway as g
from support.aio import async_test, bounded
from support.ops import item_bytes, op_of
from support.peer import ScriptedPeer
from support.wired import Wired

TRACE_ID = "4bf92f3577b34da6a3ce929d0e0e4736"
TRACEPARENT = f"00-{TRACE_ID}-00f067aa0ba902b7-01"
REQUEST = pb.Item(payload=b"order")


def in_trace(*, state: str = "vendor=a", baggage: str = "user=ana%20maria,tier=gold") -> object:
    carrier = {"traceparent": TRACEPARENT, "tracestate": state, "baggage": baggage}
    context = TraceContextTextMapPropagator().extract(carrier)
    context = W3CBaggagePropagator().extract(carrier, context)
    return otel_context.attach(context)


def leave(token: object) -> None:
    otel_context.detach(token)  # type: ignore[arg-type]


def baggage_members(trace: pb.TraceContext) -> set[str]:
    return set(trace.baggage.split(","))


@async_test
async def test_a_call_carries_the_trace_state_and_baggage_of_the_context_it_is_made_in() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        token = in_trace()
        try:
            calling = asyncio.ensure_future(wired.ostrel().call(op_of(), REQUEST))
            invocation = await (await wired.node()).invoke()
        finally:
            leave(token)
        trace = invocation.header.trace
        assert re.fullmatch(f"00-{TRACE_ID}-[0-9a-f]{{16}}-01", trace.traceparent)
        assert trace.tracestate == "vendor=a"
        assert baggage_members(trace) == {"user=ana%20maria", "tier=gold"}
        invocation.accept()
        invocation.send(g.final(payload=item_bytes(seq=1)))
        await bounded("the response", calling)


@async_test
async def test_a_call_made_in_no_trace_sends_no_trace_context() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        calling = asyncio.ensure_future(wired.ostrel().call(op_of(), REQUEST))
        invocation = await (await wired.node()).invoke()
        assert not invocation.header.HasField("trace")
        invocation.accept()
        invocation.send(g.final(payload=item_bytes(seq=1)))
        await bounded("the response", calling)


@async_test
async def test_an_attach_carries_the_trace_context_of_the_context_it_is_made_in() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        token = in_trace(state="", baggage="")
        try:
            attaching = asyncio.ensure_future(wired.ostrel().attach(op_of(), g.CALL))
            attach = await (await wired.node()).attach()
        finally:
            leave(token)
        assert attach.attached.trace.traceparent == TRACEPARENT
        attach.accept(attached=True)
        attach.send(g.final(payload=item_bytes(seq=1)))
        await bounded("the attachment", attaching)
