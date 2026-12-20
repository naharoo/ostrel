"""The W3C trace context of a call, between the OpenTelemetry context of the application and the
wire.

A Responder runs its handler under an `ostrel.handle` span that is a child of the attempt span the
node names in the invocation. With no tracer provider installed the spans are no-ops: the no-op
tracer starts its span as the span of the context it is given, so the context the node named is
passed on as it is, and nothing is sent where there is none.

The OpenTelemetry baggage of Python carries a value and no properties, and its `TraceState` holds
less than the Rust sdk accepts. What the Rust sdk puts on the wire is therefore kept here, beside
the context it came in: a handler that sends the baggage or the tracestate it received unchanged
sends the text it came in, and one that changes the baggage sends the properties of every member
whose value it left as it was.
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
_TRACESTATE = otel_context.create_key("ostrel-received-tracestate")
_LOWER_HEX = frozenset("0123456789abcdef")
_TOKEN_SYMBOLS = frozenset("!#$%&'*+-.^_`|~")
_KEY_SPECIAL = frozenset("_-*/")
_MAX_LIST_MEMBERS = 32
_MAX_FIELD_BYTES = 256
_VENDOR_BYTES = 13
_UNRESERVED = frozenset("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-._~")


@dataclass(frozen=True)
class _Member:
    value: str
    properties: str
    """What follows the first `;` of the member, trimmed and otherwise as it came."""


@dataclass(frozen=True)
class _Received:
    """The baggage a handler received, kept with the text it came in, so that a call the handler
    makes without changing the baggage sends that text as it is."""

    header: str
    members: dict[str, _Member]


@dataclass(frozen=True)
class _SentTraceState:
    """The tracestate text the Rust sdk would send for what a handler received, and the header the
    `TraceState` object had when that text was made: the text goes on the wire for as long as the
    object is as it was."""

    wire: str
    object_header: str


def _lower_hex(text: str, length: int) -> bool:
    return len(text) == length and all(character in _LOWER_HEX for character in text)


def _valid_trace_state_key(key: str) -> bool:
    raw = key.encode()
    if len(raw) > _MAX_FIELD_BYTES:
        return False
    vendor_start: int | None = None
    for position, byte in enumerate(raw):
        character = chr(byte)
        alphanumeric = "a" <= character <= "z" or "0" <= character <= "9"
        if not (alphanumeric or character in _KEY_SPECIAL or character == "@"):
            return False
        if position == 0 and not alphanumeric:
            return False
        if character == "@":
            if vendor_start is not None or len(raw) - position - 1 > _VENDOR_BYTES:
                return False
            vendor_start = position
        elif vendor_start is not None and position == vendor_start + 1 and not alphanumeric:
            return False
    return True


def _valid_trace_state_value(value: str) -> bool:
    return len(value.encode()) <= _MAX_FIELD_BYTES and "," not in value and "=" not in value


def _trace_state_pairs(text: str) -> list[tuple[str, str]] | None:
    """The members of a tracestate header the way the Rust sdk reads them, or none if any is not
    valid. The first thirty-two pieces of the text are looked at, empty ones included, and the
    rest is not read; blanks around a piece are spaces and tabs; an empty piece is skipped; a
    piece is split at its first `=` and the value loses all the `=` that follow it; a key given
    twice is no fault; an empty key is valid."""
    pieces = text.split(",")
    if pieces[-1] == "":
        pieces.pop()
    pairs: list[tuple[str, str]] = []
    for piece in pieces[:_MAX_LIST_MEMBERS]:
        member = piece.strip(" \t")
        if not member:
            continue
        key, equals, value = member.partition("=")
        value = value.lstrip("=")
        if not equals or not _valid_trace_state_key(key) or not _valid_trace_state_value(value):
            return None
        pairs.append((key, value))
    return pairs


def _trace_state_of(text: str) -> tuple[TraceState, _SentTraceState]:
    """The tracestate object of a header, and what goes on the wire for it: both empty if any
    member is not valid, never part of it.

    The object keeps what the `TraceState` of Python accepts and no more: of a key given twice
    the first, and none of an empty key, an empty value, a value that is not printable ascii, a
    key that starts with a digit and has no vendor, or a vendor that starts with a digit. The wire
    text is that of the whole list, as the Rust sdk sends it."""
    pairs = _trace_state_pairs(text) or []
    state = TraceState(pairs)
    wire = ",".join(f"{key}={value}" for key, value in pairs)
    return state, _SentTraceState(wire, state.to_header())


def _remote_span_context(sent: pb.TraceContext) -> tuple[SpanContext, _SentTraceState] | None:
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
    state, held = _trace_state_of(sent.tracestate)
    return (
        SpanContext(
            trace_id=int(trace_id, 16),
            span_id=int(span_id, 16),
            is_remote=True,
            trace_flags=TraceFlags(int(flags, 16)),
            trace_state=state,
        ),
        held,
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


def decode_baggage(text: str) -> dict[str, _Member]:
    """The members of a baggage header that are well formed. Of a key given twice the last wins."""
    members: dict[str, _Member] = {}
    for member in text.split(","):
        pair, _semicolon, properties = member.partition(";")
        key, equals, value = pair.partition("=")
        decoded = _percent_decoded(value.strip())
        if equals and decoded is not None and _is_token(key.strip()):
            members[key.strip()] = _Member(decoded, properties.strip())
    return members


def _encode_baggage(context: Context) -> str:
    """The baggage header of `context`: the text its handler received, if the baggage is as it
    came, and else its members, in key order with values percent-encoded, each with the properties
    it was received with if its value is the one it was received with. A key that is not a token
    is not sent."""
    members = {key: str(value) for key, value in baggage.get_all(context).items() if _is_token(key)}
    received = otel_context.get_value(_RECEIVED, context)
    known: dict[str, _Member] = {}
    if isinstance(received, _Received):
        if {key: member.value for key, member in received.members.items()} == members:
            return received.header
        known = received.members
    encoded = []
    for key in sorted(members):
        member = f"{key}={_percent_encoded(members[key])}"
        before = known.get(key)
        if before is not None and before.value == members[key] and before.properties:
            member += f";{before.properties}"
        encoded.append(member)
    return ",".join(encoded)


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
    tracestate = span_context.trace_state.to_header()
    held = otel_context.get_value(_TRACESTATE, context)
    if isinstance(held, _SentTraceState) and held.object_header == tracestate:
        tracestate = held.wire
    return pb.TraceContext(traceparent=traceparent, tracestate=tracestate, baggage=header)


def current_trace() -> pb.TraceContext | None:
    """The trace of the context that is current."""
    return trace_of(otel_context.get_current())


class CallSpan:
    """The `ostrel.call` span of a call, a child of the current span, whose ids and baggage the
    header of the call carries.

    It ends once the node answered the submission, whether with the call it accepted or with how it
    ended; the Rust sdk ends it with the call.
    """

    def __init__(self, op: str, tracer: Tracer | None = None) -> None:
        parent = otel_context.get_current()
        self._span = (tracer or trace.get_tracer(TRACER)).start_span(
            f"ostrel.call {op}",
            context=parent,
            kind=SpanKind.CLIENT,
            attributes={"rpc.system": "ostrel", "ostrel.op": op},
        )
        self._context = trace.set_span_in_context(self._span, parent)

    def trace(self) -> pb.TraceContext | None:
        """The context the header of the call carries."""
        return trace_of(self._context)

    def accepted(self, call_id: str) -> None:
        self._span.set_attribute("ostrel.call_id", call_id)

    def failed(self, description: str) -> None:
        self._span.set_status(Status(StatusCode.ERROR, description))

    def end(self) -> None:
        self._span.end()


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
            span_context, held = remote
            parent = trace.set_span_in_context(NonRecordingSpan(span_context), parent)
            parent = otel_context.set_value(_TRACESTATE, held, parent)
        elif sent.traceparent:
            _LOG.debug(
                "the invocation's traceparent is not a valid one, so the handler starts a trace "
                "(call %s)",
                call_id,
            )
        members = decode_baggage(sent.baggage)
        parent = otel_context.set_value(_RECEIVED, _Received(sent.baggage, members), parent)
        for key, member in members.items():
            parent = baggage.set_baggage(key, member.value, parent)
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
