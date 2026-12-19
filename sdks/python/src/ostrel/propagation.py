"""The W3C trace context of a call, between the OpenTelemetry context of the application and the
wire.

A Responder runs its handler under an `ostrel.handle` span that is a child of the attempt span the
node names in the invocation. With no tracer provider installed the spans are no-ops: the no-op
tracer starts its span as the span of the context it is given, so the context the node named is
passed on as it is, and nothing is sent where there is none.

The baggage members' properties are not kept: the OpenTelemetry baggage of Python carries a value
and no more. A handler that sends the baggage it received unchanged still sends the text it came
in, properties included.
"""

from __future__ import annotations

import logging
from dataclasses import dataclass
from typing import TYPE_CHECKING, TypeVar

from opentelemetry import baggage, trace
from opentelemetry import context as otel_context
from opentelemetry.trace import (
    NonRecordingSpan,
    SpanContext,
    SpanKind,
    Status,
    StatusCode,
    TraceFlags,
    TraceState,
)

from ostrel.gateway.v1 import gateway_pb2 as pb

if TYPE_CHECKING:
    from collections.abc import Awaitable, Callable

    from opentelemetry.context import Context
    from opentelemetry.trace import Tracer

T = TypeVar("T")

TRACER = "ostrel-sdk"
_LOG = logging.getLogger(__name__)
_RECEIVED = otel_context.create_key("ostrel-received-baggage")
_LOWER_HEX = frozenset("0123456789abcdef")
_TOKEN_SYMBOLS = frozenset("!#$%&'*+-.^_`|~")
_UNRESERVED = frozenset("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-._~")


@dataclass(frozen=True)
class _Received:
    """The baggage a handler received, kept with the text it came in, so that a call the handler
    makes without changing the baggage sends that text as it is."""

    header: str
    members: dict[str, str]


def _lower_hex(text: str, length: int) -> bool:
    return len(text) == length and all(character in _LOWER_HEX for character in text)


def _remote_span_context(sent: pb.TraceContext) -> SpanContext | None:
    """A traceparent of the one version the node writes: four fields, lower-case hex of the exact
    lengths, and neither id all zero."""
    fields = sent.traceparent.split("-")
    if len(fields) != 4 or fields[0] != "00":  # noqa: PLR2004
        return None
    _version, trace_id, span_id, flags = fields
    if not (_lower_hex(trace_id, 32) and _lower_hex(span_id, 16) and _lower_hex(flags, 2)):
        return None
    if int(trace_id, 16) == 0 or int(span_id, 16) == 0:
        return None
    return SpanContext(
        trace_id=int(trace_id, 16),
        span_id=int(span_id, 16),
        is_remote=True,
        trace_flags=TraceFlags(int(flags, 16)),
        trace_state=TraceState.from_header([sent.tracestate]) if sent.tracestate else TraceState(),
    )


def _is_token(text: str) -> bool:
    return bool(text) and all(
        character.isascii() and (character.isalnum() or character in _TOKEN_SYMBOLS)
        for character in text
    )


def _percent_decoded(text: str) -> str | None:
    data = bytearray()
    position = 0
    raw = text.encode()
    while position < len(raw):
        if raw[position] != ord("%"):
            data.append(raw[position])
            position += 1
            continue
        digits = raw[position + 1 : position + 3]
        if len(digits) != 2 or not all(chr(digit) in "0123456789abcdefABCDEF" for digit in digits):  # noqa: PLR2004
            return None
        data.append(int(digits, 16))
        position += 3
    try:
        return data.decode()
    except UnicodeDecodeError:
        return None


def _percent_encoded(text: str) -> str:
    return "".join(
        character
        if character in _UNRESERVED
        else "".join(f"%{byte:02X}" for byte in character.encode())
        for character in text
    )


def decode_baggage(text: str) -> dict[str, str]:
    """The members of a baggage header that are well formed, in the order they came."""
    members: dict[str, str] = {}
    for member in text.split(","):
        pair = member.split(";", 1)[0]
        key, equals, value = pair.partition("=")
        decoded = _percent_decoded(value.strip())
        if equals and decoded is not None and _is_token(key.strip()):
            members[key.strip()] = decoded
    return members


def _encode_baggage(context: Context) -> str:
    members = {key: str(value) for key, value in baggage.get_all(context).items()}
    received = otel_context.get_value(_RECEIVED, context)
    if isinstance(received, _Received) and received.members == members:
        return received.header
    return ",".join(f"{key}={_percent_encoded(members[key])}" for key in sorted(members))


def trace_of(context: Context) -> pb.TraceContext | None:
    """The context a call's header carries: the ids of the current span and the baggage of the
    context, or none where there is neither."""
    span_context = trace.get_current_span(context).get_span_context()
    header = _encode_baggage(context)
    if not span_context.is_valid and not header:
        return None
    traceparent = ""
    if span_context.is_valid:
        traceparent = (
            f"00-{span_context.trace_id:032x}-{span_context.span_id:016x}-"
            f"{int(span_context.trace_flags):02x}"
        )
    return pb.TraceContext(
        traceparent=traceparent, tracestate=span_context.trace_state.to_header(), baggage=header
    )


def current_trace() -> pb.TraceContext | None:
    """The trace of the context that is current."""
    return trace_of(otel_context.get_current())


def handling(
    op: str, call_id: str, sent: pb.TraceContext | None, tracer: Tracer | None = None
) -> Context:
    """The context a handler of `op`, serving `call_id`, runs in: a consumer span that is a child
    of the span `sent` names, with the baggage `sent` carries. A trace that names no usable span
    starts one."""
    parent = otel_context.Context()
    if sent is not None:
        remote = _remote_span_context(sent)
        if remote is not None:
            parent = trace.set_span_in_context(NonRecordingSpan(remote), parent)
        elif sent.traceparent:
            _LOG.debug(
                "the invocation's traceparent is not a valid one, so the handler starts a trace "
                "(call %s)",
                call_id,
            )
        members = decode_baggage(sent.baggage)
        parent = otel_context.set_value(_RECEIVED, _Received(sent.baggage, members), parent)
        for key, value in members.items():
            parent = baggage.set_baggage(key, value, parent)
    span = (tracer or trace.get_tracer(TRACER)).start_span(
        f"ostrel.handle {op}",
        context=parent,
        kind=SpanKind.CONSUMER,
        attributes={"rpc.system": "ostrel", "ostrel.op": op, "ostrel.call_id": call_id},
    )
    return trace.set_span_in_context(span, parent)


async def in_handling(
    context: Context, run: Callable[[], Awaitable[T]], failure: Callable[[T], str | None]
) -> T:
    """Runs `run` with `context` current and ends its span. `failure` says whether an output is a
    failure, and how; a handler that raises or is stopped before it answers is one that did not
    finish."""
    span = trace.get_current_span(context)
    token = otel_context.attach(context)
    finished = False
    try:
        output = await run()
        finished = True
        description = failure(output)
        if description is not None:
            span.set_status(Status(StatusCode.ERROR, description))
        return output
    finally:
        if not finished:
            span.set_status(Status(StatusCode.ERROR, "the handler did not finish"))
        span.end()
        otel_context.detach(token)
